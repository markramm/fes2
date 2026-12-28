//! `fes lint` checks for protocols: unknown slot keys in `kb.yaml`, `temporal` dates that do not
//! parse, and `locatable` coordinates that are not numbers or are out of range.

use crate::library::KbHandle;
use fes2_model::param_bounds::rank_suggestions;
use fes2_model::{LintFinding, LintSeverity, TypeSpec};
use fes2_patch::ParsedEntry;
use fes2_protocols::parse_temporal_bounds;
use serde_json::Value;
use std::collections::BTreeMap;

/// Warns on unknown protocol slot keys in `kb.yaml` and unsupported multi-slot
/// `quantifiable` / `financial` mapping shapes (e.g. `{ ceiling: { ... } }`).
pub(crate) fn lint_unknown_protocol_slots(handle: &KbHandle, findings: &mut Vec<LintFinding>) {
    let kb = handle.name();
    for (type_name, tspec) in &handle.schema().types {
        if let Some(t) = tspec.protocols.temporal.as_ref().filter(|b| b.is_mapping) {
            warn_extra_keys(kb, type_name, "temporal", &t.extra, findings);
        }
        if let Some(l) = tspec.protocols.locatable.as_ref().filter(|b| b.is_mapping) {
            warn_extra_keys(kb, type_name, "locatable", &l.extra, findings);
        }
        if let Some(c) = tspec.protocols.connective.as_ref().filter(|b| b.is_mapping) {
            warn_extra_keys(kb, type_name, "connective", &c.extra, findings);
        }
        if let Some(s) = tspec
            .protocols
            .synthesizing
            .as_ref()
            .filter(|b| b.is_mapping)
        {
            warn_extra_keys(kb, type_name, "synthesizing", &s.extra, findings);
        }
        if let Some(i) = tspec
            .protocols
            .identifiable
            .as_ref()
            .filter(|b| b.is_mapping)
        {
            warn_extra_keys(kb, type_name, "identifiable", &i.extra, findings);
        }
        if let Some(v) = tspec.protocols.verifiable.as_ref().filter(|b| b.is_mapping) {
            warn_extra_keys(kb, type_name, "verifiable", &v.extra, findings);
        }
        for (proto, qb_opt) in [
            ("quantifiable", &tspec.protocols.quantifiable),
            ("financial", &tspec.protocols.financial),
        ] {
            if let Some(qb) = qb_opt.as_ref().filter(|b| b.is_mapping) {
                if qb.bare_list {
                    let mut finding = LintFinding::new(
                        kb,
                        None,
                        "kb.yaml",
                        LintSeverity::Warning,
                        "unknown_protocol_slot",
                        format!(
                            "type '{type_name}' protocol '{proto}' uses an unsupported bare list shape; it will not be indexed"
                        ),
                    );
                    finding.hint = Some(
                        "wrap multiple slot bindings under `entries: [{ ... }]` instead of a bare list"
                            .to_owned(),
                    );
                    findings.push(finding);
                }
                warn_quantity_extra(kb, type_name, proto, &qb.extra, findings);
                for slot in qb.inline.iter().chain(qb.entries.iter()) {
                    warn_quantity_extra(kb, type_name, proto, &slot.extra, findings);
                }
            }
        }
    }
}

fn warn_extra_keys(
    kb: &str,
    type_name: &str,
    proto: &str,
    extra: &BTreeMap<String, Value>,
    findings: &mut Vec<LintFinding>,
) {
    if extra.is_empty() {
        return;
    }
    let known = fes2_model::protocol_bindings::known_slot_keys_for(proto);
    for key in extra.keys() {
        let (best, _) = rank_suggestions(key, known);
        let mut finding = LintFinding::new(
            kb,
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "unknown_protocol_slot",
            format!("type '{type_name}' protocol '{proto}' declares unknown slot key '{key}'"),
        );
        if let Some(suggestion) = best {
            finding.hint = Some(format!("did you mean '{suggestion}'?"));
        } else if !known.is_empty() {
            finding.hint = Some(format!("valid '{proto}' slots: {}", known.join(", ")));
        }
        findings.push(finding);
    }
}

fn warn_quantity_extra(
    kb: &str,
    type_name: &str,
    proto: &str,
    extra: &BTreeMap<String, Value>,
    findings: &mut Vec<LintFinding>,
) {
    for (key, val) in extra {
        if val.is_object() || val.is_array() {
            let mut finding = LintFinding::new(
                kb,
                None,
                "kb.yaml",
                LintSeverity::Warning,
                "unknown_protocol_slot",
                format!(
                    "type '{type_name}' protocol '{proto}' has unsupported multi-slot shape '{key}'; it will not be indexed"
                ),
            );
            finding.hint = Some(
                "use `entries: [{ ... }]` for multiple slots or `each: <list_field>` for list fields"
                    .to_owned(),
            );
            findings.push(finding);
        } else {
            let mut single = BTreeMap::new();
            single.insert(key.clone(), val.clone());
            warn_extra_keys(kb, type_name, proto, &single, findings);
        }
    }
}

/// Warns on unparseable `temporal` dates/intervals and out-of-range / non-numeric `locatable`
/// coordinates in a single entry's frontmatter.
pub(crate) fn lint_entry_protocol_values(
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) {
    if let Some(t) = tspec.protocols.temporal.as_ref().filter(|b| b.is_mapping) {
        if t.each.is_none() {
            let mut start_bound = None;
            let mut end_bound = None;
            for (slot, field_opt) in [
                ("point", t.point.as_deref()),
                ("start", t.start.as_deref()),
                ("end", t.end.as_deref()),
            ] {
                if let Some(field) = field_opt {
                    let parsed_bound =
                        check_temporal_field(kb, id, rel_path, (slot, field), parsed, findings);
                    if slot == "start" {
                        start_bound = parsed_bound;
                    } else if slot == "end" {
                        end_bound = parsed_bound;
                    }
                }
            }
            if let (Some((s_start, _, _)), Some((_, e_end, _))) = (start_bound, end_bound) {
                if s_start > e_end {
                    findings.push(LintFinding::new(
                        kb,
                        Some(id.to_owned()),
                        rel_path,
                        LintSeverity::Warning,
                        "invalid_temporal_value",
                        "temporal interval has start after end".to_owned(),
                    ));
                }
            }
        }
    }
    if let Some(l) = tspec.protocols.locatable.as_ref().filter(|b| b.is_mapping) {
        if let Some(field) = l.lat.as_deref() {
            check_coord_field(
                kb,
                id,
                rel_path,
                ("lat", field, -90.0, 90.0),
                parsed,
                findings,
            );
        }
        if let Some(field) = l.lon.as_deref() {
            check_coord_field(
                kb,
                id,
                rel_path,
                ("lon", field, -180.0, 180.0),
                parsed,
                findings,
            );
        }
    }
}

fn check_temporal_field(
    kb: &str,
    id: &str,
    rel_path: &str,
    (slot, field): (&str, &str),
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) -> Option<(i64, i64, &'static str)> {
    let val = parsed.fields.get(field)?;
    let owned_num: String;
    let raw: &str = match val {
        Value::Null => return None,
        Value::String(s) => s.trim(),
        Value::Number(n) if n.is_i64() || n.is_u64() => {
            owned_num = n.to_string();
            owned_num.as_str()
        }
        Value::Number(_) | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {
            findings.push(LintFinding::new(
                kb,
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Warning,
                "invalid_temporal_value",
                format!("temporal.{slot} field '{field}' is not a date string or year"),
            ));
            return None;
        }
    };
    if raw.is_empty() {
        return None;
    }
    let bounds = parse_temporal_bounds(raw);
    if bounds.is_none() {
        findings.push(LintFinding::new(
            kb,
            Some(id.to_owned()),
            rel_path,
            LintSeverity::Warning,
            "invalid_temporal_value",
            format!("temporal.{slot} field '{field}' has unparseable date '{raw}'"),
        ));
    }
    bounds
}

fn check_coord_field(
    kb: &str,
    id: &str,
    rel_path: &str,
    (slot, field, min, max): (&str, &str, f64, f64),
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) {
    let Some(val) = parsed.fields.get(field) else {
        return;
    };
    let num = match val {
        Value::Null => return,
        Value::Number(n) => n.as_f64(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return;
            }
            trimmed.parse::<f64>().ok()
        }
        Value::Bool(_) | Value::Array(_) | Value::Object(_) => None,
    };
    match num {
        Some(n) if n.is_finite() && n >= min && n <= max => {}
        _ => {
            findings.push(LintFinding::new(
                kb,
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Warning,
                "invalid_coord_value",
                format!(
                    "locatable.{slot} field '{field}' must be a number in [{min}, {max}], got {val}"
                ),
            ));
        }
    }
}
