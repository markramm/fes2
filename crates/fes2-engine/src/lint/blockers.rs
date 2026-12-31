//! `unclearable_blocker` lint: queue links that wait for a state their target can never reach.

use crate::queue::readiness::is_work_item;
use crate::queue::rules::extract_blocked_by;
use crate::queue::slots::{claimable_slots_for, ClaimableSlots};
use crate::validate::LintValidationContext;
use fes2_model::{
    is_default_settled_status, split_entry_ref, Capability, FesError, LintFinding, LintSeverity,
    StateMachineSpec, TypeSpec,
};
use fes2_patch::ParsedEntry;
use serde_json::Value;
use std::collections::HashSet;

/// Warns about each `blocked_by` link, and each `depends_on` link to a work item, that keeps an
/// open work item out of the queue forever. Missing targets are left to `broken_link`.
pub(crate) fn lint_unclearable_blockers(
    vctx: &LintValidationContext<'_>,
    (id, rel_path): (&str, &str),
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    let Some(slots) = claimable_slots_for(tspec) else {
        return Ok(());
    };
    if !enforces_blockers(&slots) {
        return Ok(());
    }
    let status = parsed
        .fields
        .get(&slots.state_field)
        .and_then(Value::as_str);
    if status.is_some_and(|s| tspec.is_status_settled(s)) {
        return Ok(());
    }
    let fields: serde_json::Map<String, Value> = parsed
        .fields
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let blocked_by = slots.blocked_by_field.as_str();
    for (field, only_work_items) in [(blocked_by, false), ("depends_on", true)] {
        for raw in extract_blocked_by(&fields, field) {
            let Some(reason) = never_settles(vctx, &raw, only_work_items)? else {
                continue;
            };
            let mut finding = LintFinding::new(
                vctx.handle.name(),
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Warning,
                "unclearable_blocker",
                format!("{field} '{raw}' can never clear: {reason}"),
            );
            finding.hint =
                Some("Remove the link, or use a relation that does not block.".to_owned());
            findings.push(finding);
        }
    }
    Ok(())
}

fn enforces_blockers(slots: &ClaimableSlots) -> bool {
    slots.exclusions.exclude_blocked
        || slots
            .ready_gates
            .iter()
            .any(|g| g == "no_unresolved_blockers")
}

/// Why the entry `raw` points at can never settle, or `None` when it can, already has, is missing
/// or unreadable, or does not block.
fn never_settles(
    vctx: &LintValidationContext<'_>,
    raw: &str,
    only_work_items: bool,
) -> Result<Option<String>, FesError> {
    let (kb_opt, target_id) = split_entry_ref(raw);
    let kb = kb_opt.unwrap_or_else(|| vctx.handle.name());
    let Ok(target_kb) = vctx.scoped.resolve_kb_for(Some(kb), Capability::Read) else {
        return Ok(None);
    };
    let Some(summary) = vctx.index.get_entry_summary(target_kb.name(), target_id)? else {
        return Ok(None);
    };
    let etype = &summary.entry_type;
    let Some(tspec) = target_kb.schema().get_type_spec(etype) else {
        return Ok(None);
    };
    if only_work_items && !is_work_item(Some(tspec)) {
        return Ok(None);
    }
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(&summary.fields_json).unwrap_or_default();
    let slots = claimable_slots_for(tspec);
    let sm = tspec.state_machine.as_ref();
    let state_field = slots
        .as_ref()
        .map(|s| s.state_field.as_str())
        .or_else(|| sm.map(|m| m.field.as_str()))
        .unwrap_or("status");
    let state = fields.get(state_field).and_then(Value::as_str);
    Ok(match (sm, state) {
        (Some(sm), _) if sm.settled.is_empty() => {
            Some(format!("type '{etype}' declares no settled state"))
        }
        (Some(sm), Some(state)) if !can_reach_settled(sm, state) => Some(format!(
            "type '{etype}' has no transition path from '{state}' to a settled state"
        )),
        (None, None) if !declares_settling_state(tspec, state_field) => Some(format!(
            "type '{etype}' has no state that counts as settled"
        )),
        (Some(_) | None, Some(_) | None) => None,
    })
}

/// An undeclared current state is a schema error reported elsewhere, so it is not judged here.
fn can_reach_settled(sm: &StateMachineSpec, state: &str) -> bool {
    let known = |s: &str| sm.states.iter().any(|x| x.eq_ignore_ascii_case(s));
    let settled = |s: &str| sm.settled.iter().any(|x| x.eq_ignore_ascii_case(s));
    if sm.transitions.is_empty() || !known(state) {
        return true;
    }
    let mut seen = HashSet::new();
    let mut pending = vec![state.to_ascii_lowercase()];
    while let Some(current) = pending.pop() {
        if settled(&current) {
            return true;
        }
        if seen.insert(current.clone()) {
            pending.extend(
                sm.transitions
                    .iter()
                    .filter(|t| t.from.eq_ignore_ascii_case(&current))
                    .flat_map(|t| t.to.iter().map(|s| s.to_ascii_lowercase())),
            );
        }
    }
    false
}

/// Without a state machine the queue falls back to the default settled states.
fn declares_settling_state(tspec: &TypeSpec, state_field: &str) -> bool {
    tspec.fields.get(state_field).is_some_and(|f| {
        f.options.is_empty() || f.options.iter().any(|o| is_default_settled_status(o))
    })
}
