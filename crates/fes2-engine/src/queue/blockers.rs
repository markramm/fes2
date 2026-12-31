//! Lists the blockers and dependencies of an item that are not yet in a settled state.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::queue::gates::ClaimableEntryInfo;
use crate::queue::readiness::is_work_item;
use crate::queue::rules::extract_blocked_by;
use crate::queue::slots::claimable_slots_for;
use fes2_index::SqliteIndex;
use fes2_model::{is_default_settled_status, split_entry_ref, Capability, FesError};
use serde_json::Value;

pub(crate) fn collect_unresolved_blockers(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    kb: &str,
    info: &ClaimableEntryInfo<'_>,
    include_depends_on: bool,
) -> Result<Vec<String>, FesError> {
    let blocked_by_refs = extract_blocked_by(&info.fields, &info.slots.blocked_by_field);
    let depends_on_refs = if include_depends_on {
        extract_blocked_by(&info.fields, "depends_on")
    } else {
        Vec::new()
    };
    if blocked_by_refs.is_empty() && depends_on_refs.is_empty() {
        return Ok(Vec::new());
    }
    let mut unresolved = Vec::new();
    for raw in blocked_by_refs {
        let (kb_opt, bid) = split_entry_ref(&raw);
        let bkb = kb_opt.unwrap_or(kb);
        if !direct_blocker_is_settled(scoped, index, bkb, bid)? {
            unresolved.push(format!("blocked_by '{raw}'"));
        }
    }
    for raw in depends_on_refs {
        let (kb_opt, did) = split_entry_ref(&raw);
        let dkb = kb_opt.unwrap_or(kb);
        if !direct_dep_is_settled_or_absent(scoped, index, dkb, did)? {
            unresolved.push(format!("depends_on '{raw}'"));
        }
    }
    Ok(unresolved)
}

fn direct_blocker_is_settled(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    bkb: &str,
    bid: &str,
) -> Result<bool, FesError> {
    let Ok(blocker_kb) = scoped.resolve_kb_for(Some(bkb), Capability::Read) else {
        return Ok(false);
    };
    let Some(summary) = index.get_entry_summary(blocker_kb.name(), bid)? else {
        return Ok(false);
    };
    Ok(is_summary_settled(
        blocker_kb,
        &summary.entry_type,
        &summary.fields_json,
    ))
}

fn direct_dep_is_settled_or_absent(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    dkb: &str,
    did: &str,
) -> Result<bool, FesError> {
    let Ok(dep_kb) = scoped.resolve_kb_for(Some(dkb), Capability::Read) else {
        return Ok(true);
    };
    let Some(summary) = index.get_entry_summary(dep_kb.name(), did)? else {
        return Ok(true);
    };
    Ok(
        !is_work_item(dep_kb.schema().get_type_spec(&summary.entry_type))
            || is_summary_settled(dep_kb, &summary.entry_type, &summary.fields_json),
    )
}

fn is_summary_settled(handle: &KbHandle, entry_type: &str, fields_json: &str) -> bool {
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(fields_json).unwrap_or_default();
    let tspec = handle.schema().get_type_spec(entry_type);
    let slots = tspec.and_then(claimable_slots_for);
    let sm = tspec.and_then(|t| t.state_machine.as_ref());
    let state_field = slots
        .as_ref()
        .map(|s| s.state_field.as_str())
        .or_else(|| sm.map(|m| m.field.as_str()))
        .unwrap_or("status");
    let status = fields
        .get(state_field)
        .and_then(Value::as_str)
        .or_else(|| fields.get("status").and_then(Value::as_str))
        .unwrap_or("open");
    tspec.map_or_else(
        || is_default_settled_status(status),
        |spec| spec.is_status_settled(status),
    )
}
