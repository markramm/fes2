//! Durable claims: claims recorded in the KB's files (frontmatter and a `.kb/meta/` record), so
//! workers with separate cache directories see them.
//!
//! Reads who holds a claim and whether it has expired, and builds the patch and the records that
//! release one.

pub(crate) use super::durable_index::{
    active_durable_claim_holder_from_index, inspect_indexed_claim_state,
    item_status_and_claim_ready, latest_indexed_claim_released_after, IndexedClaimQuery,
};

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::queue::slots::{claimable_slots_for, ClaimableSlots};
use crate::queue::work_log::{append_queue_meta_record, next_queue_meta_id};
use chrono::{DateTime, SecondsFormat, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{Capability, FesError, FieldType, MetaKind, MetaRecord, PatchOp, TypeSpec};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DiskClaimState {
    Active {
        holder: String,
        from_meta: bool,
        run_id: Option<String>,
    },
    Expired {
        previous_holder: String,
    },
    Unclaimed,
}

impl DiskClaimState {
    pub(crate) fn active_holder(&self) -> Option<&str> {
        match self {
            Self::Active { holder, .. } => Some(holder.as_str()),
            Self::Expired { .. } | Self::Unclaimed => None,
        }
    }

    pub(crate) fn active_run_id(&self) -> Option<&str> {
        match self {
            Self::Active { run_id, .. } => run_id.as_deref(),
            Self::Expired { .. } | Self::Unclaimed => None,
        }
    }
}

pub(crate) struct DiskClaimQuery<'a> {
    pub handle: &'a KbHandle,
    pub tspec: &'a TypeSpec,
    pub slots: &'a ClaimableSlots,
    pub clean_id: &'a str,
    pub disk_status: &'a str,
    pub current_assignee: Option<&'a str>,
    pub enforce_frontmatter_holder: bool,
}

pub(crate) struct DurableReleaseMeta<'a> {
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub previous_holder: &'a str,
    pub force: bool,
}

pub(crate) struct DurableHolderQuery<'a> {
    pub handle: &'a KbHandle,
    pub tspec: &'a TypeSpec,
    pub slots: &'a ClaimableSlots,
    pub clean_id: &'a str,
    pub disk_status: &'a str,
    pub current_assignee: Option<&'a str>,
}

pub(crate) fn can_set_in_progress_state(tspec: &TypeSpec, slots: &ClaimableSlots) -> bool {
    if let Some(sm) = &tspec.state_machine {
        return sm
            .states
            .iter()
            .any(|s| s.eq_ignore_ascii_case(&slots.effective_in_progress_state));
    }
    match tspec.fields.get(&slots.state_field) {
        Some(fspec) if fspec.field_type == FieldType::Select => fspec
            .options
            .iter()
            .any(|opt| opt.eq_ignore_ascii_case(&slots.effective_in_progress_state)),
        Some(_) => true,
        None => false,
    }
}

fn read_meta_records(handle: &KbHandle, clean_id: &str) -> Option<Vec<MetaRecord>> {
    handle.read_active_meta_records_by_id(clean_id)
}

pub(crate) fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

pub(crate) fn has_durable_claim_meta_record(handle: &KbHandle, clean_id: &str) -> bool {
    read_meta_records(handle, clean_id).is_some_and(|records| {
        records
            .iter()
            .any(|rec| rec.data.contains_key("durable_claim"))
    })
}

/// Returns `true` if `.kb/meta/` shows a durable-claim release or review recorded at or after
/// `since` with no subsequent `claimed`/`renewed` record (indicating a stale local WAL lease).
pub(crate) fn latest_durable_claim_released_after(
    handle: &KbHandle,
    clean_id: &str,
    since: DateTime<Utc>,
) -> bool {
    let Some(records) = read_meta_records(handle, clean_id) else {
        return false;
    };
    for rec in records.iter().rev() {
        if let Some(dc) = rec.data.get("durable_claim").and_then(Value::as_object) {
            return matches!(dc.get("action").and_then(Value::as_str), Some("released"))
                && rec.ts >= since;
        }
        if rec.kind == MetaKind::Review && rec.ts >= since {
            return true;
        }
    }
    false
}

pub(crate) fn latest_durable_claim_meta_holder(
    handle: &KbHandle,
    clean_id: &str,
) -> Option<String> {
    let records = read_meta_records(handle, clean_id)?;
    let latest = records
        .iter()
        .rev()
        .find_map(|rec| rec.data.get("durable_claim").and_then(Value::as_object))?;
    if !matches!(
        latest.get("action").and_then(Value::as_str),
        Some("claimed" | "renewed")
    ) {
        return None;
    }
    latest
        .get("worker_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// Holder of the latest durable claim record, unless it was released or has expired.
pub(crate) fn active_claim_meta_holder(handle: &KbHandle, clean_id: &str) -> Option<String> {
    let records = read_meta_records(handle, clean_id)?;
    let latest = records
        .iter()
        .rev()
        .find_map(|rec| rec.data.get("durable_claim").and_then(Value::as_object))?;
    let expires_at = latest.get("expires_at").and_then(Value::as_str);
    if expires_at
        .and_then(parse_rfc3339_utc)
        .is_some_and(|dt| dt <= Utc::now())
    {
        return None;
    }
    latest_durable_claim_meta_holder(handle, clean_id)
}

pub(crate) fn frontmatter_fallback_claim_state(
    slots: &ClaimableSlots,
    in_claimed_state: bool,
    current_assignee: Option<&str>,
    enforce_frontmatter_holder: bool,
) -> DiskClaimState {
    let check_frontmatter =
        enforce_frontmatter_holder || slots.write_through || slots.allows_in_progress_reclaim();
    if check_frontmatter && in_claimed_state {
        if let Some(holder) = current_assignee.map(str::trim).filter(|s| !s.is_empty()) {
            return DiskClaimState::Active {
                holder: holder.to_owned(),
                from_meta: false,
                run_id: None,
            };
        }
    }
    DiskClaimState::Unclaimed
}

/// Inspects on-disk claim state across `.kb/meta/` (`durable_claim` records with TTL expiry)
/// and live frontmatter (`status == claimed_state` + non-empty `assignee`) so workers with
/// separate `FES2_CACHE_DIR` directories or legacy v1 tools never double-claim.
pub(crate) fn inspect_disk_claim_state(q: &DiskClaimQuery<'_>) -> DiskClaimState {
    if q.tspec.is_status_settled(q.disk_status)
        || q.disk_status.eq_ignore_ascii_case(&q.slots.review_state)
    {
        return DiskClaimState::Unclaimed;
    }
    let in_claimed_state = q
        .disk_status
        .eq_ignore_ascii_case(&q.slots.effective_in_progress_state);
    if can_set_in_progress_state(q.tspec, q.slots) && !in_claimed_state {
        return DiskClaimState::Unclaimed;
    }
    let check_assignee_match =
        q.tspec.fields.contains_key(&q.slots.assignee_field) || q.slots.write_through;
    if let Some(records) = read_meta_records(q.handle, q.clean_id) {
        if let Some(meta_state) = scan_meta_claim_records(&records, q, check_assignee_match) {
            return meta_state;
        }
    }
    frontmatter_fallback_claim_state(
        q.slots,
        in_claimed_state,
        q.current_assignee,
        q.enforce_frontmatter_holder,
    )
}

fn scan_meta_claim_records(
    records: &[MetaRecord],
    q: &DiskClaimQuery<'_>,
    check_assignee_match: bool,
) -> Option<DiskClaimState> {
    for rec in records.iter().rev() {
        if let Some(dc) = rec.data.get("durable_claim").and_then(Value::as_object) {
            let action = dc.get("action").and_then(Value::as_str);
            if !matches!(action, Some("claimed" | "renewed")) {
                return None;
            }
            let worker = dc
                .get("worker_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            if check_assignee_match && q.current_assignee.map(str::trim) != Some(worker) {
                return None;
            }
            let expired = dc
                .get("expires_at")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_utc)
                .is_some_and(|dt| dt <= Utc::now());
            if expired {
                return Some(DiskClaimState::Expired {
                    previous_holder: worker.to_owned(),
                });
            }
            let run_id = dc
                .get("run_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            return Some(DiskClaimState::Active {
                holder: worker.to_owned(),
                from_meta: true,
                run_id,
            });
        }
        if rec.kind == MetaKind::Review {
            return None;
        }
        if let Some(tr) = rec.data.get("transition").and_then(Value::as_object) {
            if tr
                .get("to")
                .and_then(Value::as_str)
                .is_some_and(|to| !to.eq_ignore_ascii_case(&q.slots.effective_in_progress_state))
            {
                return None;
            }
        }
    }
    None
}

pub(crate) fn active_durable_claim_holder(q: &DurableHolderQuery<'_>) -> Option<String> {
    inspect_disk_claim_state(&DiskClaimQuery {
        handle: q.handle,
        tspec: q.tspec,
        slots: q.slots,
        clean_id: q.clean_id,
        disk_status: q.disk_status,
        current_assignee: q.current_assignee,
        enforce_frontmatter_holder: false,
    })
    .active_holder()
    .map(str::to_owned)
}

/// Single shared readiness predicate for disk status + on-disk claim state across
/// `queue ready`, `queue pull-next`, `queue check-ready`, `queue claim`, and `orient --claim`.
pub(crate) fn is_disk_status_claimable_for(
    slots: &ClaimableSlots,
    disk_status: &str,
    disk_claim: &DiskClaimState,
) -> bool {
    match disk_claim {
        DiskClaimState::Active { .. } => false,
        DiskClaimState::Expired { .. } => {
            slots.is_state_claimable(disk_status)
                || disk_status.eq_ignore_ascii_case(&slots.effective_in_progress_state)
        }
        DiskClaimState::Unclaimed => slots.is_state_claimable(disk_status),
    }
}

pub(crate) fn build_claim_meta_record(
    action: &str,
    worker: &str,
    run_id: Option<&str>,
    expires_at: DateTime<Utc>,
) -> MetaRecord {
    let mut claim_obj = serde_json::Map::new();
    claim_obj.insert("action".to_owned(), json!(action));
    claim_obj.insert("worker_id".to_owned(), json!(worker));
    if let Some(rid) = run_id {
        claim_obj.insert("run_id".to_owned(), json!(rid));
    }
    claim_obj.insert(
        "expires_at".to_owned(),
        json!(expires_at.to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    let mut data = BTreeMap::new();
    data.insert("durable_claim".to_owned(), Value::Object(claim_obj));
    let (now, rec_id) = next_queue_meta_id();
    let note = if action == "renewed" {
        format!("durable claim renewed by {worker}")
    } else {
        format!("durable claim acquired by {worker}")
    };
    let mut record = MetaRecord::simple(rec_id, now, worker.to_owned(), MetaKind::WorkLog, note);
    record.data = data;
    record
}

pub(crate) fn can_unset_assignee(
    tspec: &TypeSpec,
    slots: &ClaimableSlots,
    fields: &serde_json::Map<String, Value>,
) -> bool {
    let unsettable = tspec
        .fields
        .get(&slots.assignee_field)
        .map_or(slots.write_through, |f| !f.required);
    unsettable
        && fields
            .get(&slots.assignee_field)
            .and_then(Value::as_str)
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
}

pub(crate) fn durable_release_patch_ops(
    tspec: &TypeSpec,
    slots: &ClaimableSlots,
    disk_status: &str,
    fields: &serde_json::Map<String, Value>,
    previous_holder: &str,
) -> Vec<PatchOp> {
    let mut ops = Vec::new();
    if disk_status.eq_ignore_ascii_case(&slots.effective_in_progress_state) {
        if let Some(target_state) = pick_release_dispatchable_state(tspec, slots, disk_status) {
            ops.push(PatchOp::Set {
                field: slots.state_field.clone(),
                value: Value::String(target_state),
            });
        }
    }
    if can_unset_assignee(tspec, slots, fields)
        && fields
            .get(&slots.assignee_field)
            .and_then(Value::as_str)
            .map(str::trim)
            == Some(previous_holder)
    {
        ops.push(PatchOp::Unset {
            field: slots.assignee_field.clone(),
        });
    }
    ops
}

pub(crate) fn maybe_release_durable_claim_after_manual_patch(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    kb: &str,
    clean_id: &str,
    ops: &[PatchOp],
) -> Result<(), FesError> {
    let Ok(handle) = scoped.resolve_kb_for(Some(kb), Capability::Read) else {
        return Ok(());
    };
    let Some(prev_holder) = latest_durable_claim_meta_holder(handle, clean_id) else {
        return Ok(());
    };
    let Some(summary) = index.get_entry_summary(kb, clean_id)? else {
        return Ok(());
    };
    let Some(tspec) = handle.schema().get_type_spec(&summary.entry_type) else {
        return Ok(());
    };
    let Some(slots) = claimable_slots_for(tspec) else {
        return Ok(());
    };
    let touched_field = |name: &str| {
        ops.iter().any(|op| match op {
            PatchOp::Set { field, .. }
            | PatchOp::Append { field, .. }
            | PatchOp::Remove { field, .. }
            | PatchOp::Unset { field } => field == name,
            PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => false,
        })
    };
    if !touched_field(&slots.state_field) && !touched_field(&slots.assignee_field) {
        return Ok(());
    }
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let disk_status = fields
        .get(&slots.state_field)
        .and_then(Value::as_str)
        .or_else(|| fields.get("status").and_then(Value::as_str))
        .unwrap_or("open");
    let current_assignee = fields
        .get(&slots.assignee_field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let still_active = active_durable_claim_holder(&DurableHolderQuery {
        handle,
        tspec,
        slots: &slots,
        clean_id,
        disk_status,
        current_assignee,
    });
    if still_active.as_deref() != Some(prev_holder.as_str()) {
        record_durable_claim_released_meta(
            handle,
            index,
            &DurableReleaseMeta {
                clean_id,
                caller: &scoped.principal().actor,
                previous_holder: &prev_holder,
                force: false,
            },
        )?;
    }
    Ok(())
}

pub(crate) fn pick_release_dispatchable_state(
    tspec: &TypeSpec,
    slots: &ClaimableSlots,
    from_status: &str,
) -> Option<String> {
    let mut candidates: Vec<&str> = Vec::new();
    if let Some(explicit) = slots.release_state.as_deref() {
        candidates.push(explicit);
    }
    for st in &slots.dispatchable_states {
        if !candidates.iter().any(|c| c.eq_ignore_ascii_case(st)) {
            candidates.push(st.as_str());
        }
    }
    if let Some(sm) = &tspec.state_machine {
        if !sm.transitions.is_empty() {
            for cand in &candidates {
                if let Some(canonical) = sm.transitions.iter().find_map(|r| {
                    if !r.from.eq_ignore_ascii_case(from_status) {
                        return None;
                    }
                    r.to.iter().find(|t| t.eq_ignore_ascii_case(cand)).cloned()
                }) {
                    return Some(canonical);
                }
            }
            return None;
        }
        for cand in &candidates {
            if let Some(canonical) = sm.states.iter().find(|s| s.eq_ignore_ascii_case(cand)) {
                return Some(canonical.clone());
            }
        }
    }
    candidates
        .first()
        .map(|s| crate::queue::rules::canonicalize_state_name(tspec, &slots.state_field, s))
}

pub(crate) fn build_release_meta_record(params: &DurableReleaseMeta<'_>) -> MetaRecord {
    let mut data = BTreeMap::new();
    data.insert(
        "durable_claim".to_owned(),
        json!({
            "action": "released",
            "worker_id": params.caller,
            "previous_holder": params.previous_holder,
            "forced": params.force,
        }),
    );
    let (now, rec_id) = next_queue_meta_id();
    let mut record = MetaRecord::simple(
        rec_id,
        now,
        params.caller.to_owned(),
        MetaKind::WorkLog,
        format!("durable claim released by {}", params.caller),
    );
    record.data = data;
    record
}

pub(crate) fn record_durable_claim_released_meta(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &DurableReleaseMeta<'_>,
) -> Result<(), FesError> {
    let record = build_release_meta_record(params);
    append_queue_meta_record(handle, params.clean_id, &record, index)
}

pub(crate) fn release_after_workflow(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    clean_id: &str,
    caller: &str,
    durable_holder: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    let key = handle.lease_key(clean_id);
    let _ = index.release_lease(&key, (!force).then_some(caller))?;
    if let Some(prev_holder) = durable_holder {
        let meta = DurableReleaseMeta {
            clean_id,
            caller,
            previous_holder: prev_holder,
            force,
        };
        record_durable_claim_released_meta(handle, index, &meta)?;
    }
    Ok(())
}

pub(crate) fn release_review_leases(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    clean_id: &str,
    reviewer: &str,
) -> Result<Option<fes2_model::LeaseRecord>, FesError> {
    let key = handle.lease_key(clean_id);
    let _ = index.release_lease(&key, None)?;
    if let Some(prev_holder) = latest_durable_claim_meta_holder(handle, clean_id) {
        let rel = DurableReleaseMeta {
            clean_id,
            caller: reviewer,
            previous_holder: &prev_holder,
            force: false,
        };
        record_durable_claim_released_meta(handle, index, &rel)?;
    }
    index.active_lease_for(&key)
}
