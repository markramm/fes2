use crate::authz::ScopedLibrary;
use crate::fs_lock::KbWriteLock;
use crate::library::KbHandle;
use chrono::Utc;
use fes2_index::SqliteIndex;
use fes2_model::{
    split_entry_ref, Capability, EntryId, ErrorCode, FesError, LeaseRecord, MetaKind, MetaRecord,
    QueueItem, TypeSpec,
};
use fes2_patch::encode_meta_jsonl_line;
use std::collections::{BTreeMap, HashMap};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

static QUEUE_META_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) struct ClaimableSlots {
    pub state_field: String,
    pub dispatchable_states: Vec<String>,
    pub effective_in_progress_state: String,
    pub blocked_by_field: String,
    pub priority_field: String,
    pub rank_field: String,
    pub settled: Vec<String>,
}

pub(crate) struct CollectedQueue {
    pub items: Vec<QueueItem>,
    pub dispatchable_by_type: HashMap<(String, String), Vec<String>>,
    pub settled_by_type: HashMap<(String, String), Vec<String>>,
    pub status_by_ref: HashMap<(String, String), (String, String)>,
    pub depends_on_by_ref: HashMap<(String, String), Vec<String>>,
    pub active_leases: Vec<LeaseRecord>,
}

pub(crate) fn claimable_slots_for(tspec: &TypeSpec) -> Option<ClaimableSlots> {
    let has_proto = tspec.protocols.contains_key("claimable");
    let has_in_progress = tspec
        .state_machine
        .as_ref()
        .is_some_and(|sm| sm.states.iter().any(|s| s == "in_progress"));
    if !has_proto && !has_in_progress {
        return None;
    }
    let proto_map = tspec
        .protocols
        .get("claimable")
        .and_then(serde_yaml::Value::as_mapping);
    let slot_str = |key: &str, default_val: &str| -> String {
        proto_map
            .and_then(|m| m.get(serde_yaml::Value::String(key.to_owned())))
            .and_then(serde_yaml::Value::as_str)
            .unwrap_or(default_val)
            .to_owned()
    };
    let dispatchable_states: Vec<String> = proto_map
        .and_then(|m| m.get(serde_yaml::Value::String("dispatchable_states".to_owned())))
        .and_then(serde_yaml::Value::as_sequence)
        .map(|seq| {
            seq.iter()
                .filter_map(serde_yaml::Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| vec!["accepted".into(), "open".into(), "ready".into()]);
    let default_state = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let settled = tspec
        .state_machine
        .as_ref()
        .map_or_else(|| vec!["done".to_owned()], |sm| sm.settled.clone());

    Some(ClaimableSlots {
        state_field: slot_str("state", default_state),
        dispatchable_states,
        effective_in_progress_state: slot_str("effective_in_progress_state", "in_progress"),
        blocked_by_field: slot_str("blocked_by", "blocked_by"),
        priority_field: slot_str("priority", "priority"),
        rank_field: slot_str("rank", "rank"),
        settled,
    })
}

pub(crate) fn extract_blocked_by(
    fields: &serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Vec<String> {
    match fields.get(field) {
        Some(serde_json::Value::Array(arr)) => arr
            .iter()
            .filter_map(serde_yaml_or_json_str)
            .map(str::to_owned)
            .collect(),
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn serde_yaml_or_json_str(v: &serde_json::Value) -> Option<&str> {
    v.as_str()
}

fn blocker_is_settled(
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
                || matches!(bstatus.as_str(), "done" | "wont_do" | "retired"),
                |settled| settled.iter().any(|s| s == bstatus),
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
    let tspec = blocker_kb.schema().types.get(&summary.entry_type);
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
    if let Some(sl) = slots {
        return sl.settled.iter().any(|s| s == bstatus);
    }
    if let Some(machine) = sm {
        return machine.settled.iter().any(|s| s == bstatus);
    }
    matches!(bstatus, "done" | "wont_do" | "retired")
}

fn dep_is_settled_or_absent(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    dkb: &str,
    did: &str,
) -> bool {
    if collected
        .status_by_ref
        .contains_key(&(dkb.to_owned(), did.to_owned()))
    {
        return blocker_is_settled(scoped, index, collected, dkb, did);
    }
    let Ok(dep_kb) = scoped.resolve_kb_for(Some(dkb), Capability::Read) else {
        return true;
    };
    let Some(summary) = index.get_entry_summary(dep_kb.name(), did) else {
        return true;
    };
    let tspec = dep_kb.schema().types.get(&summary.entry_type);
    let has_state_machine =
        tspec.is_some_and(|t| claimable_slots_for(t).is_some() || t.state_machine.is_some());
    if !has_state_machine {
        return true;
    }
    blocker_is_settled(scoped, index, collected, dkb, did)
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

pub(crate) fn is_item_ready(
    item: &QueueItem,
    collected: &CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
) -> bool {
    if item.lease.is_some() {
        return false;
    }
    let st = item.disk_status.to_ascii_lowercase();
    let is_dispatchable = collected
        .dispatchable_by_type
        .get(&(item.kb.clone(), item.entry_type.clone()))
        .map_or_else(
            || matches!(st.as_str(), "accepted" | "open" | "ready"),
            |allowed| allowed.iter().any(|s| s == &st),
        );
    if !is_dispatchable {
        return false;
    }
    !has_unresolved_blocker(item, collected, scoped, index)
}

#[derive(Debug, Clone)]
pub(crate) struct BoardLaneSpec {
    pub name: String,
    pub states: Vec<String>,
    pub include_active_leases: bool,
}

pub(crate) fn board_lanes_for(tspec: &TypeSpec) -> Option<Vec<BoardLaneSpec>> {
    let lanes_seq = tspec
        .protocols
        .get("claimable")?
        .as_mapping()?
        .get(serde_yaml::Value::String("board".to_owned()))?
        .as_mapping()?
        .get(serde_yaml::Value::String("lanes".to_owned()))?
        .as_sequence()?;

    let mut out = Vec::new();
    for item in lanes_seq {
        let Some(map) = item.as_mapping() else {
            continue;
        };
        let Some(name) = map
            .get(serde_yaml::Value::String("name".to_owned()))
            .and_then(serde_yaml::Value::as_str)
        else {
            continue;
        };
        let states = map
            .get(serde_yaml::Value::String("states".to_owned()))
            .and_then(serde_yaml::Value::as_sequence)
            .map(|seq| {
                seq.iter()
                    .filter_map(serde_yaml::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let include_active_leases = map
            .get(serde_yaml::Value::String(
                "include_active_leases".to_owned(),
            ))
            .and_then(serde_yaml::Value::as_bool)
            .unwrap_or(false);
        out.push(BoardLaneSpec {
            name: name.to_owned(),
            states,
            include_active_leases,
        });
    }
    (!out.is_empty()).then_some(out)
}

fn resolve_board_lane(item: &QueueItem, specs: &[BoardLaneSpec]) -> Option<String> {
    if item.lease.is_some() {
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
) -> BTreeMap<String, Vec<QueueItem>> {
    let mut specs_by_type: HashMap<(String, String), Vec<BoardLaneSpec>> = HashMap::new();
    let mut lanes: BTreeMap<String, Vec<QueueItem>> = BTreeMap::new();
    let _ = scoped;

    for h in handles {
        for (tname, tspec) in &h.schema().types {
            if let Some(board_specs) = board_lanes_for(tspec) {
                for spec in &board_specs {
                    lanes.entry(spec.name.clone()).or_default();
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

    lanes
}

pub(crate) fn append_transition_work_log(
    handle: &KbHandle,
    actor: &str,
    clean_id: &str,
    note: &str,
    index: &mut SqliteIndex,
) -> Result<(), FesError> {
    let _guard = KbWriteLock::acquire(handle)?;
    let eid = EntryId::parse_lenient(clean_id)?;
    let now = Utc::now();
    let seq = QUEUE_META_SEQ.fetch_add(1, Ordering::Relaxed);
    let record = MetaRecord {
        id: format!("m-{}-{seq}", now.timestamp_millis()),
        ts: now,
        author: actor.to_owned(),
        kind: MetaKind::WorkLog,
        target: "entry".to_owned(),
        quote: None,
        value_hash: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.to_owned(),
    };
    let meta_dir = handle.root_dir().join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let meta_path = meta_dir.join(eid.encoded_meta_filename());
    let line = encode_meta_jsonl_line(&record)?;
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&meta_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    f.write_all(line.as_bytes())
        .and_then(|()| f.sync_all())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    index.sync_kb(&handle.as_disk_source())?;
    Ok(())
}
