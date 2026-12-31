//! Whether an item can be pulled now: its blockers, its dependencies and the gates on its board lane.

use crate::authz::ScopedLibrary;
use crate::queue::collect::CollectedQueue;
use crate::queue::slots::claimable_slots_for;
use crate::validate::state_rules::resolve_dotted_path;
use crate::validate::validate_entry_fields;
use chrono::Utc;
use fes2_index::SqliteIndex;
use fes2_model::{
    is_default_settled_status, split_entry_ref, Capability, EntryId, EntryKey, FesError,
    MetaRecord, QueueItem, TypeSpec,
};
use fes2_patch::parse_entry_lenient;

pub(crate) fn blocker_is_settled(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    collected: &CollectedQueue,
    bkb: &str,
    bid: &str,
) -> Result<bool, FesError> {
    if let Some((btype, bstatus)) = collected.status_by_ref.get(&EntryKey::new(bkb, bid)) {
        return Ok(collected
            .settled_by_type
            .get(&(bkb.to_owned(), btype.clone()))
            .map_or_else(
                || is_default_settled_status(bstatus),
                |settled| settled.iter().any(|s| s.eq_ignore_ascii_case(bstatus)),
            ));
    }
    let Ok(blocker_kb) = scoped.resolve_kb_for(Some(bkb), Capability::Read) else {
        return Ok(false);
    };
    let Some(summary) = index.get_entry_summary(blocker_kb.name(), bid)? else {
        return Ok(false);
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
    Ok(tspec.map_or_else(
        || is_default_settled_status(bstatus),
        |spec| spec.is_status_settled(bstatus),
    ))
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
) -> Result<bool, FesError> {
    let key = EntryKey::new(dkb, did);
    if let Some((dtype, _)) = collected.status_by_ref.get(&key) {
        let is_work_item = collected
            .slots_by_type
            .contains_key(&(key.kb, dtype.clone()));
        return Ok(!is_work_item || blocker_is_settled(scoped, index, collected, dkb, did)?);
    }
    let Ok(dep_kb) = scoped.resolve_kb_for(Some(dkb), Capability::Read) else {
        return Ok(true);
    };
    let Some(summary) = index.get_entry_summary(dep_kb.name(), did)? else {
        return Ok(true);
    };
    Ok(
        !is_work_item(dep_kb.schema().get_type_spec(&summary.entry_type))
            || blocker_is_settled(scoped, index, collected, dkb, did)?,
    )
}

pub(crate) fn has_unresolved_blocker(
    item: &QueueItem,
    collected: &CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
) -> Result<bool, FesError> {
    for raw_blocker in &item.blocked_by {
        let (kb_opt, bid) = split_entry_ref(raw_blocker);
        let bkb = kb_opt.unwrap_or(&item.kb);
        if !blocker_is_settled(scoped, index, collected, bkb, bid)? {
            return Ok(true);
        }
    }
    if let Some(deps) = collected
        .depends_on_by_ref
        .get(&EntryKey::new(item.kb.clone(), item.id.clone()))
    {
        for raw_dep in deps {
            let (kb_opt, did) = split_entry_ref(raw_dep);
            let dkb = kb_opt.unwrap_or(&item.kb);
            if !dep_is_settled_or_absent(scoped, index, collected, dkb, did)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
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
) -> Result<Vec<String>, FesError> {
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
        return Ok(Vec::new());
    }
    let Ok(handle) = scoped.resolve_kb_for(Some(kb), Capability::Read) else {
        return Ok(Vec::new());
    };
    let Some(rel_path) = index.entry_rel_path(kb, id)? else {
        return Ok(Vec::new());
    };
    let Ok(raw) = handle.read_entry_raw(&rel_path) else {
        return Ok(Vec::new());
    };
    let Ok(parsed) = parse_entry_lenient(&raw, id) else {
        return Ok(Vec::new());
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
    Ok(missing)
}

/// The items of `collected` that can be pulled now.
pub(crate) fn ready_items<'c>(
    collected: &'c CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    include_future_retest: bool,
) -> Result<Vec<&'c QueueItem>, FesError> {
    let mut ready = Vec::new();
    for item in &collected.items {
        if is_item_ready(item, collected, scoped, index, include_future_retest)? {
            ready.push(item);
        }
    }
    Ok(ready)
}

fn is_item_ready(
    item: &QueueItem,
    collected: &CollectedQueue,
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    include_future_retest: bool,
) -> Result<bool, FesError> {
    if item.lease.is_some() {
        return Ok(false);
    }
    if collected
        .parked_by_ref
        .contains_key(&EntryKey::new(item.kb.clone(), item.id.clone()))
    {
        return Ok(false);
    }
    if !include_future_retest
        && super::rules::future_retest_reason(item.retest_after.as_deref(), Utc::now().date_naive())
            .is_some()
    {
        return Ok(false);
    }
    if collected
        .excluded_by_ref
        .contains_key(&EntryKey::new(item.kb.clone(), item.id.clone()))
    {
        return Ok(false);
    }
    let slots_opt = collected
        .slots_by_type
        .get(&(item.kb.clone(), item.entry_type.clone()));
    let exclude_blocked = slots_opt.is_none_or(|s| s.exclusions.exclude_blocked);
    if exclude_blocked && has_unresolved_blocker(item, collected, scoped, index)? {
        return Ok(false);
    }
    match slots_opt {
        Some(slots) => {
            let indexed_claim = collected
                .durable_claims
                .get(&EntryKey::new(item.kb.clone(), item.id.clone()));
            if !crate::queue::durable::item_status_and_claim_ready(
                scoped,
                index,
                item,
                slots,
                indexed_claim,
            )? {
                return Ok(false);
            }
            let missing =
                missing_board_gates(scoped, index, &item.kb, &item.id, &slots.ready_gates)?;
            Ok(missing.is_empty())
        }
        None => Ok(matches!(
            item.disk_status.to_ascii_lowercase().as_str(),
            "accepted" | "open" | "ready"
        )),
    }
}
