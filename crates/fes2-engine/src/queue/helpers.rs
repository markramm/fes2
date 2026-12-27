pub(crate) use super::rules::extract_blocked_by;

use crate::authz::ScopedLibrary;
use crate::files::lock::KbWriteLock;
use crate::library::KbHandle;
use crate::validate::state_rules::resolve_dotted_path;
use crate::validate::validate_entry_fields;
use chrono::{DateTime, Utc};
use fes2_index::{IndexedDurableClaim, SqliteIndex};
use fes2_model::{
    is_default_settled_status, split_entry_ref, Capability, EntryId, FesError, LeaseRecord,
    MetaKind, MetaRecord, QueueItem, TypeSpec,
};
use fes2_patch::parse_entry_lenient;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

static QUEUE_META_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub(crate) struct ClaimableSlots {
    pub state_field: String,
    pub assignee_field: String,
    pub has_explicit_assignee_slot: bool,
    pub blocked_by_field: String,
    pub priority_field: String,
    pub rank_field: String,
    pub parked_awaiting_field: String,
    pub retest_after_field: String,
    pub ask_field: String,
    pub dispatchable_states: Vec<String>,
    pub effective_in_progress_state: String,
    pub claimed_state: Option<String>,
    pub review_state: String,
    pub approved_state: String,
    pub ready_gates: Vec<String>,
    pub review_gates: Vec<String>,
    pub done_gates: Vec<String>,
    pub settled: Vec<String>,
    pub write_through: bool,
    pub release_state: Option<String>,
    pub default_ttl_secs: Option<u64>,
    pub claimable_states: Vec<String>,
    pub allow_reclaim_in_progress: bool,
    pub exclusions: super::rules::ClaimableExclusions,
    pub ask_slots: super::rules::ClaimableAskSlots,
}

pub(crate) struct CollectedQueue {
    pub items: Vec<QueueItem>,
    pub settled_by_type: HashMap<(String, String), Vec<String>>,
    pub slots_by_type: HashMap<(String, String), ClaimableSlots>,
    pub status_by_ref: HashMap<(String, String), (String, String)>,
    pub depends_on_by_ref: HashMap<(String, String), Vec<String>>,
    pub parked_by_ref: HashMap<(String, String), String>,
    pub excluded_by_ref: HashMap<(String, String), Vec<String>>,
    pub active_leases: Vec<LeaseRecord>,
    pub durable_claims: HashMap<(String, String), IndexedDurableClaim>,
}

pub(crate) fn claimable_slots_for(tspec: &TypeSpec) -> Option<ClaimableSlots> {
    let claimable = tspec.protocols.claimable.as_ref()?;
    let opt = |val: Option<&str>, default_val: &str| -> String {
        val.map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_val)
            .to_owned()
    };
    let dispatchable_states: Vec<String> = if claimable.dispatchable_states.is_empty() {
        vec!["accepted".to_owned(), "open".to_owned(), "ready".to_owned()]
    } else {
        claimable
            .dispatchable_states
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let (ready_gates, review_gates, done_gates) = match &claimable.board {
        Some(board) => (
            board.gates.ready.clone(),
            board.gates.review.clone(),
            board.gates.done.clone(),
        ),
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    let default_state = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let state_field = opt(claimable.state.as_deref(), default_state);
    let has_explicit_assignee_slot = claimable
        .assignee
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("assignee"));
    let settled = tspec.effective_settled_states();
    let policy = super::rules::parse_claimable_policy_config(claimable);
    let claimed_state = policy
        .claimed_state
        .as_deref()
        .map(|st| super::rules::canonicalize_state_name(tspec, &state_field, st));
    let raw_in_progress = policy.claimed_state.unwrap_or_else(|| {
        opt(
            claimable.effective_in_progress_state.as_deref(),
            "in_progress",
        )
    });
    let effective_in_progress_state =
        super::rules::canonicalize_state_name(tspec, &state_field, &raw_in_progress);
    let release_state = policy
        .release_state
        .map(|st| super::rules::canonicalize_state_name(tspec, &state_field, &st));

    Some(ClaimableSlots {
        state_field,
        assignee_field: opt(claimable.assignee.as_deref(), "assignee"),
        has_explicit_assignee_slot,
        blocked_by_field: opt(claimable.blocked_by.as_deref(), "blocked_by"),
        priority_field: opt(claimable.priority.as_deref(), "priority"),
        rank_field: opt(claimable.rank.as_deref(), "rank"),
        parked_awaiting_field: opt(claimable.parked_awaiting.as_deref(), "parked_awaiting"),
        retest_after_field: opt(claimable.retest_after.as_deref(), "retest_after"),
        ask_field: opt(claimable.ask.as_deref(), "ask"),
        dispatchable_states,
        effective_in_progress_state,
        claimed_state,
        review_state: opt(claimable.review_state.as_deref(), "review"),
        approved_state: opt(claimable.approved_state.as_deref(), "done"),
        ready_gates,
        review_gates,
        done_gates,
        settled,
        write_through: policy.write_through,
        release_state,
        default_ttl_secs: policy.default_ttl_secs,
        claimable_states: policy.claimable_states,
        allow_reclaim_in_progress: policy.allow_reclaim_in_progress,
        exclusions: super::rules::parse_claimable_exclusions(claimable),
        ask_slots: super::rules::parse_claimable_ask_slots(claimable),
    })
}

pub(crate) fn blocker_is_settled(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    bkb: &str,
    bid: &str,
) -> bool {
    if let Some((btype, bstatus)) = collected
        .status_by_ref
        .get(&(bkb.to_owned(), bid.to_owned()))
    {
        return collected
            .settled_by_type
            .get(&(bkb.to_owned(), btype.clone()))
            .map_or_else(
                || is_default_settled_status(bstatus),
                |settled| settled.iter().any(|s| s.eq_ignore_ascii_case(bstatus)),
            );
    }
    let Ok(blocker_kb) = scoped.resolve_kb_for(Some(bkb), Capability::Read) else {
        return false;
    };
    let Some(summary) = index.get_entry_summary(blocker_kb.name(), bid) else {
        return false;
    };
    let fields: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let tspec = blocker_kb.schema().get_type_spec(&summary.entry_type);
    let slots = tspec.and_then(claimable_slots_for);
    let sm = tspec.and_then(|t| t.state_machine.as_ref());
    let state_field = slots
        .as_ref()
        .map(|s| s.state_field.as_str())
        .or_else(|| sm.map(|m| m.field.as_str()))
        .unwrap_or("status");
    let bstatus = fields
        .get(state_field)
        .and_then(serde_json::Value::as_str)
        .or_else(|| fields.get("status").and_then(serde_json::Value::as_str))
        .unwrap_or("open");
    tspec.map_or_else(
        || is_default_settled_status(bstatus),
        |spec| spec.is_status_settled(bstatus),
    )
}

/// Whether entries of this type are queue work items. Only these block through `depends_on`: other
/// types may have a lifecycle, but its end (a retired product) is not what a dependent waits for.
pub(crate) fn is_work_item(tspec: Option<&TypeSpec>) -> bool {
    tspec.is_some_and(|t| t.protocols.claimable.is_some())
}

pub(crate) fn dep_is_settled_or_absent(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    dkb: &str,
    did: &str,
) -> bool {
    let key = (dkb.to_owned(), did.to_owned());
    if let Some((dtype, _)) = collected.status_by_ref.get(&key) {
        let is_work_item = collected
            .slots_by_type
            .contains_key(&(key.0, dtype.clone()));
        return !is_work_item || blocker_is_settled(scoped, index, collected, dkb, did);
    }
    let Ok(dep_kb) = scoped.resolve_kb_for(Some(dkb), Capability::Read) else {
        return true;
    };
    let Some(summary) = index.get_entry_summary(dep_kb.name(), did) else {
        return true;
    };
    !is_work_item(dep_kb.schema().get_type_spec(&summary.entry_type))
        || blocker_is_settled(scoped, index, collected, dkb, did)
}

pub(crate) fn has_unresolved_blocker(
    item: &QueueItem,
    collected: &CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
) -> bool {
    for raw_blocker in &item.blocked_by {
        let (kb_opt, bid) = split_entry_ref(raw_blocker);
        let bkb = kb_opt.unwrap_or(&item.kb);
        if !blocker_is_settled(scoped, index, collected, bkb, bid) {
            return true;
        }
    }
    if let Some(deps) = collected
        .depends_on_by_ref
        .get(&(item.kb.clone(), item.id.clone()))
    {
        for raw_dep in deps {
            let (kb_opt, did) = split_entry_ref(raw_dep);
            let dkb = kb_opt.unwrap_or(&item.kb);
            if !dep_is_settled_or_absent(scoped, index, collected, dkb, did) {
                return true;
            }
        }
    }
    false
}

fn field_is_non_empty(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
    }
}

pub(crate) fn missing_board_gates(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    gates: &[String],
) -> Vec<String> {
    let checkable: Vec<&str> = gates
        .iter()
        .map(String::as_str)
        .filter(|g| {
            g.starts_with("has_section:")
                || g.starts_with("has_field:")
                || g.starts_with("has_meta:")
                || *g == "lint_clean"
        })
        .collect();
    if checkable.is_empty() {
        return Vec::new();
    }
    let Ok(handle) = scoped.resolve_kb_for(Some(kb), Capability::Read) else {
        return Vec::new();
    };
    let Some(rel_path) = index.entry_rel_path(kb, id) else {
        return Vec::new();
    };
    let Ok(raw) = handle.read_entry_raw(&rel_path) else {
        return Vec::new();
    };
    let Ok(parsed) = parse_entry_lenient(&raw, id) else {
        return Vec::new();
    };
    let meta_records: Option<Vec<MetaRecord>> = checkable
        .iter()
        .any(|g| g.starts_with("has_meta:"))
        .then(|| {
            handle
                .read_active_meta_records_by_id(id)
                .unwrap_or_default()
        });
    let mut missing = Vec::new();
    for gate in checkable {
        if let Some(req_heading) = gate.strip_prefix("has_section:") {
            let slug = EntryId::slugify(req_heading);
            let has_heading = parsed
                .headings
                .iter()
                .any(|h| h.slug == slug || h.title.eq_ignore_ascii_case(req_heading));
            if !has_heading {
                missing.push(gate.to_owned());
            }
        } else if let Some(req_field) = gate.strip_prefix("has_field:") {
            let ok = resolve_dotted_path(&parsed.fields, req_field).is_some_and(field_is_non_empty);
            if !ok {
                missing.push(gate.to_owned());
            }
        } else if let Some(req_kind) = gate.strip_prefix("has_meta:") {
            let norm = req_kind.trim().to_ascii_lowercase().replace('-', "_");
            let ok = meta_records.as_deref().is_some_and(|recs| {
                recs.iter()
                    .any(|r| r.kind.as_str().eq_ignore_ascii_case(&norm))
            });
            if !ok {
                missing.push(gate.to_owned());
            }
        } else if gate == "lint_clean" {
            let etype = parsed
                .fields
                .get("type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("note");
            if validate_entry_fields(handle, etype, &parsed.fields).is_err() {
                missing.push(gate.to_owned());
            }
        }
    }
    missing
}

pub(crate) fn is_item_ready(
    item: &QueueItem,
    collected: &CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    include_future_retest: bool,
) -> bool {
    if item.lease.is_some() {
        return false;
    }
    if collected
        .parked_by_ref
        .contains_key(&(item.kb.clone(), item.id.clone()))
    {
        return false;
    }
    if !include_future_retest
        && super::rules::future_retest_reason(item.retest_after.as_deref(), Utc::now().date_naive())
            .is_some()
    {
        return false;
    }
    if collected
        .excluded_by_ref
        .contains_key(&(item.kb.clone(), item.id.clone()))
    {
        return false;
    }
    let slots_opt = collected
        .slots_by_type
        .get(&(item.kb.clone(), item.entry_type.clone()));
    let exclude_blocked = slots_opt.is_none_or(|s| s.exclusions.exclude_blocked);
    if exclude_blocked && has_unresolved_blocker(item, collected, scoped, index) {
        return false;
    }
    match slots_opt {
        Some(slots) => {
            let indexed_claim = collected
                .durable_claims
                .get(&(item.kb.clone(), item.id.clone()));
            if !crate::queue::durable::item_status_and_claim_ready(
                scoped,
                index,
                item,
                slots,
                indexed_claim,
            ) {
                return false;
            }
            missing_board_gates(scoped, index, &item.kb, &item.id, &slots.ready_gates).is_empty()
        }
        None => matches!(
            item.disk_status.to_ascii_lowercase().as_str(),
            "accepted" | "open" | "ready"
        ),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct BoardLaneSpec {
    pub name: String,
    pub states: Vec<String>,
    pub include_active_leases: bool,
}

pub(crate) fn board_lanes_for(tspec: &TypeSpec) -> Option<Vec<BoardLaneSpec>> {
    let lanes = &tspec.protocols.claimable.as_ref()?.board.as_ref()?.lanes;
    let out: Vec<BoardLaneSpec> = lanes
        .iter()
        .map(|l| BoardLaneSpec {
            name: l.name.clone(),
            states: l.states.clone(),
            include_active_leases: l.include_active_leases,
        })
        .collect();
    (!out.is_empty()).then_some(out)
}

fn resolve_board_lane(item: &QueueItem, specs: &[BoardLaneSpec]) -> Option<String> {
    if item.lease.is_some()
        || !item
            .effective_status
            .eq_ignore_ascii_case(&item.disk_status)
    {
        if let Some(lane) = specs.iter().find(|l| l.include_active_leases) {
            return Some(lane.name.clone());
        }
        if let Some(lane) = specs.iter().find(|l| {
            l.states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&item.effective_status))
        }) {
            return Some(lane.name.clone());
        }
    }
    specs
        .iter()
        .find(|l| {
            l.states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&item.disk_status))
        })
        .map(|l| l.name.clone())
}

pub(crate) fn project_board_lanes(
    scoped: &ScopedLibrary<'_>,
    handles: &[&KbHandle],
    items: Vec<QueueItem>,
    include_settled: bool,
) -> (Vec<String>, BTreeMap<String, Vec<QueueItem>>) {
    let mut specs_by_type: HashMap<(String, String), Vec<BoardLaneSpec>> = HashMap::new();
    let mut lane_order: Vec<String> = Vec::new();
    let mut lanes: BTreeMap<String, Vec<QueueItem>> = BTreeMap::new();
    let _ = scoped;

    for h in handles {
        for (tname, tspec) in &h.schema().types {
            if let Some(board_specs) = board_lanes_for(tspec) {
                for spec in &board_specs {
                    if !include_settled && super::rules::is_settled_board_lane(tspec, spec) {
                        continue;
                    }
                    if !lanes.contains_key(&spec.name) {
                        lane_order.push(spec.name.clone());
                        lanes.insert(spec.name.clone(), Vec::new());
                    }
                }
                specs_by_type.insert((h.name().to_owned(), tname.clone()), board_specs);
            }
        }
    }

    for item in items {
        if let Some(specs) = specs_by_type.get(&(item.kb.clone(), item.entry_type.clone())) {
            if let Some(lane_name) = resolve_board_lane(&item, specs) {
                lanes.entry(lane_name).or_default().push(item);
                continue;
            }
        }
        lanes
            .entry(item.effective_status.clone())
            .or_default()
            .push(item);
    }

    for lane_name in lanes.keys() {
        if !lane_order.contains(lane_name) {
            lane_order.push(lane_name.clone());
        }
    }

    (lane_order, lanes)
}

pub(crate) struct TransitionLogParams<'a> {
    pub actor: &'a str,
    pub id: &'a str,
    pub from_status: &'a str,
    pub to_status: &'a str,
    pub reason: Option<&'a str>,
}

pub(crate) fn next_queue_meta_id() -> (DateTime<Utc>, String) {
    let now = Utc::now();
    let seq = QUEUE_META_SEQ.fetch_add(1, Ordering::Relaxed);
    (now, format!("m-{}-{seq}", now.timestamp_millis()))
}

pub(crate) fn append_queue_meta_record(
    handle: &KbHandle,
    clean_id: &str,
    record: &MetaRecord,
    index: &mut SqliteIndex,
) -> Result<(), FesError> {
    let _guard = KbWriteLock::acquire(handle)?;
    let eid = EntryId::parse_lenient(clean_id)?;
    crate::meta::append_meta_record_line(handle, &eid, record)?;
    index.sync_kb(&handle.as_disk_source())?;
    Ok(())
}

pub(crate) fn append_transition_work_log(
    handle: &KbHandle,
    index: &mut SqliteIndex,
    params: &TransitionLogParams<'_>,
) -> Result<(), FesError> {
    let clean_reason = params.reason.map(str::trim).filter(|r| !r.is_empty());
    let note = match clean_reason {
        Some(r) => format!("{} -> {}: {r}", params.from_status, params.to_status),
        None => format!("{} -> {}", params.from_status, params.to_status),
    };
    let mut data = BTreeMap::new();
    data.insert(
        "transition".to_owned(),
        serde_json::json!({
            "from": params.from_status,
            "to": params.to_status,
        }),
    );
    if let Some(r) = clean_reason {
        data.insert("reason".to_owned(), serde_json::Value::String(r.to_owned()));
    }
    let (now, rec_id) = next_queue_meta_id();
    let mut record = MetaRecord::simple(
        rec_id,
        now,
        params.actor.to_owned(),
        MetaKind::WorkLog,
        note,
    );
    record.data = data;
    append_queue_meta_record(handle, params.id, &record, index)
}
