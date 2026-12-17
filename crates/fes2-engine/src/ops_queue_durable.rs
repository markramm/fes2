use crate::authz::ScopedLibrary;
use crate::fs_lock::{atomic_write_bytes, KbWriteLock};
use crate::library::KbHandle;
use crate::ops_queue_gates::ClaimableEntryInfo;
use crate::ops_queue_helpers::{
    append_queue_meta_record, claimable_slots_for, next_queue_meta_id, ClaimableSlots,
};
use crate::ops_write::exec_patch;
use crate::ops_write_paths::resolve_contained_md_path;
use chrono::{DateTime, SecondsFormat, Utc};
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, EntryId, ErrorCode, FesError, FieldType, MetaKind, MetaRecord, PatchOp,
    PatchRequest, TypeSpec,
};
use fes2_patch::{compute_blake3_hex, parse_meta_jsonl};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub(crate) struct DurableClaimApply<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub worker: &'a str,
    pub run_id: Option<&'a str>,
    pub expires_at: DateTime<Utc>,
    pub info: &'a ClaimableEntryInfo<'a>,
}

pub(crate) struct DurableClaimRelease<'a> {
    pub handle: &'a KbHandle,
    pub clean_id: &'a str,
    pub caller: &'a str,
    pub previous_holder: &'a str,
    pub force: bool,
    pub info: &'a ClaimableEntryInfo<'a>,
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
    let eid = EntryId::parse_lenient(clean_id).ok()?;
    let raw = handle.read_meta_raw(&eid).ok()??;
    parse_meta_jsonl(&raw).ok()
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
    if latest.get("action").and_then(Value::as_str) != Some("claimed") {
        return None;
    }
    latest
        .get("worker_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn active_durable_claim_run_id(handle: &KbHandle, clean_id: &str) -> Option<String> {
    let records = read_meta_records(handle, clean_id)?;
    let latest = records
        .iter()
        .rev()
        .find_map(|rec| rec.data.get("durable_claim").and_then(Value::as_object))?;
    if latest.get("action").and_then(Value::as_str) != Some("claimed") {
        return None;
    }
    latest
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub(crate) fn active_durable_claim_holder(q: &DurableHolderQuery<'_>) -> Option<String> {
    if q.tspec.is_status_settled(q.disk_status)
        || q.disk_status.eq_ignore_ascii_case(&q.slots.review_state)
    {
        return None;
    }
    if can_set_in_progress_state(q.tspec, q.slots)
        && !q
            .disk_status
            .eq_ignore_ascii_case(&q.slots.effective_in_progress_state)
    {
        return None;
    }
    let records = read_meta_records(q.handle, q.clean_id)?;
    for rec in records.iter().rev() {
        if let Some(dc) = rec.data.get("durable_claim").and_then(Value::as_object) {
            if dc.get("action").and_then(Value::as_str) != Some("claimed") {
                return None;
            }
            let worker = dc
                .get("worker_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())?;
            if q.tspec.fields.contains_key(&q.slots.assignee_field)
                && q.current_assignee.map(str::trim) != Some(worker)
            {
                return None;
            }
            return Some(worker.to_owned());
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

pub(crate) fn apply_durable_claim_on_disk(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &DurableClaimApply<'_>,
) -> Result<String, FesError> {
    let slots = &params.info.slots;
    let tspec = params.info.tspec;
    let mut ops = Vec::new();
    let mut resulting_status = params.info.disk_status.clone();

    if can_set_in_progress_state(tspec, slots)
        && !params
            .info
            .disk_status
            .eq_ignore_ascii_case(&slots.effective_in_progress_state)
    {
        ops.push(PatchOp::Set {
            field: slots.state_field.clone(),
            value: Value::String(slots.effective_in_progress_state.clone()),
        });
        resulting_status = slots.effective_in_progress_state.clone();
    }
    if tspec.fields.contains_key(&slots.assignee_field) {
        ops.push(PatchOp::Set {
            field: slots.assignee_field.clone(),
            value: Value::String(params.worker.to_owned()),
        });
    }
    let mut rollback_target: Option<(PathBuf, Vec<u8>)> = None;
    let mut patched_hash: Option<String> = None;
    if !ops.is_empty() {
        let rel_path = index
            .entry_rel_path(params.handle.name(), params.clean_id)
            .ok_or_else(|| {
                FesError::new(
                    ErrorCode::NotFound,
                    format!(
                        "entry '{}:{}' not found in index",
                        params.handle.name(),
                        params.clean_id
                    ),
                )
            })?;
        let abs_path = resolve_contained_md_path(params.handle, &rel_path, "durable claim")?;
        let orig_bytes = std::fs::read(&abs_path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed reading '{}' before durable claim: {e}",
                    abs_path.display()
                ),
            )
        })?;
        let write_out = exec_patch(
            scoped,
            index,
            &PatchRequest {
                kb: Some(params.handle.name().to_owned()),
                id: params.clean_id.to_owned(),
                expect_hash: Some(params.info.content_hash.clone()),
                reason: Some(format!("durable claim by {}", params.worker)),
                ops,
                ..PatchRequest::default()
            },
        )?;
        if write_out.changed && compute_blake3_hex(&orig_bytes) == params.info.content_hash {
            rollback_target = Some((abs_path, orig_bytes));
            patched_hash = Some(write_out.content_hash);
        }
    }

    let record = build_durable_claim_meta_record(params);
    if let Err(err) = append_queue_meta_record(params.handle, params.clean_id, &record, index) {
        if let (Some((abs_path, orig_bytes)), Some(expected_patched)) =
            (rollback_target, patched_hash)
        {
            rollback_durable_claim_md(
                params.handle,
                index,
                &abs_path,
                &orig_bytes,
                &expected_patched,
            );
        }
        return Err(err);
    }
    Ok(resulting_status)
}

fn build_durable_claim_meta_record(params: &DurableClaimApply<'_>) -> MetaRecord {
    let mut claim_obj = serde_json::Map::new();
    claim_obj.insert("action".to_owned(), json!("claimed"));
    claim_obj.insert("worker_id".to_owned(), json!(params.worker));
    if let Some(rid) = params.run_id {
        claim_obj.insert("run_id".to_owned(), json!(rid));
    }
    claim_obj.insert(
        "expires_at".to_owned(),
        json!(params
            .expires_at
            .to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    let mut data = BTreeMap::new();
    data.insert("durable_claim".to_owned(), Value::Object(claim_obj));
    let (now, rec_id) = next_queue_meta_id();
    MetaRecord {
        id: rec_id,
        ts: now,
        author: params.worker.to_owned(),
        kind: MetaKind::WorkLog,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data,
        note: format!("durable claim acquired by {}", params.worker),
    }
}

fn rollback_durable_claim_md(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    abs_path: &std::path::Path,
    orig_bytes: &[u8],
    expected_patched: &str,
) {
    if let Ok(_guard) = KbWriteLock::acquire(handle) {
        let matches_patched = std::fs::read(abs_path)
            .ok()
            .is_some_and(|cur| compute_blake3_hex(&cur) == expected_patched);
        if matches_patched && atomic_write_bytes(abs_path, orig_bytes).is_ok() {
            let _ = index.sync_kb(&handle.as_disk_source());
        }
    }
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
    if tspec
        .fields
        .get(&slots.assignee_field)
        .is_some_and(|f| !f.required)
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

pub(crate) fn release_durable_claim_on_disk(
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    params: &DurableClaimRelease<'_>,
) -> Result<(), FesError> {
    scoped.require_capability(params.handle.name(), Capability::Write)?;
    let ops = durable_release_patch_ops(
        params.info.tspec,
        &params.info.slots,
        &params.info.disk_status,
        &params.info.fields,
        params.previous_holder,
    );
    if !ops.is_empty() {
        exec_patch(
            scoped,
            index,
            &PatchRequest {
                kb: Some(params.handle.name().to_owned()),
                id: params.clean_id.to_owned(),
                expect_hash: Some(params.info.content_hash.clone()),
                reason: Some(format!("durable claim released by {}", params.caller)),
                ops,
                ..PatchRequest::default()
            },
        )?;
    }
    record_durable_claim_released_meta(
        params.handle,
        index,
        &DurableReleaseMeta {
            clean_id: params.clean_id,
            caller: params.caller,
            previous_holder: params.previous_holder,
            force: params.force,
        },
    )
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
    let Some(summary) = index.get_entry_summary(kb, clean_id) else {
        return Ok(());
    };
    let Some(tspec) = handle.schema().types.get(&summary.entry_type) else {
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
    if let Some(sm) = &tspec.state_machine {
        if !sm.transitions.is_empty() {
            for cand in &slots.dispatchable_states {
                let allowed = sm.transitions.iter().any(|r| {
                    r.from.eq_ignore_ascii_case(from_status)
                        && r.to.iter().any(|t| t.eq_ignore_ascii_case(cand))
                });
                if allowed {
                    return Some(cand.clone());
                }
            }
            return None;
        }
    }
    slots.dispatchable_states.first().cloned()
}

pub(crate) fn record_durable_claim_released_meta(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &DurableReleaseMeta<'_>,
) -> Result<(), FesError> {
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
    let record = MetaRecord {
        id: rec_id,
        ts: now,
        author: params.caller.to_owned(),
        kind: MetaKind::WorkLog,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data,
        note: format!("durable claim released by {}", params.caller),
    };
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
