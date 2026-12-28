//! Checks a field value against its declared type, the fields an entry's state requires
//! (`state_requirements`), and that no two open entries share a `unique_while_open` key.

use crate::library::KbHandle;
use chrono::{DateTime, NaiveDate};
use fes2_index::SqliteIndex;
use fes2_model::{
    DedupeSpec, ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType, FieldViolation,
    LintFinding, LintSeverity, TypeSpec,
};
use std::collections::{BTreeMap, BTreeSet};

/// Formats an actionable `expected` hint for a missing required field (emitting enum options for `select`).
pub(crate) fn expected_type_hint(fspec: &FieldSpec) -> String {
    match fspec.field_type {
        FieldType::Select if !fspec.options.is_empty() => fspec.options.join(" | "),
        FieldType::Date => "YYYY-MM-DD (or RFC3339 timestamp)".to_owned(),
        FieldType::Timestamp => "RFC3339 timestamp".to_owned(),
        FieldType::Text => "string".to_owned(),
        FieldType::Number => "number".to_owned(),
        FieldType::Boolean => "boolean".to_owned(),
        FieldType::Select => "select".to_owned(),
        FieldType::Sequence => "sequence string".to_owned(),
        FieldType::List => "list".to_owned(),
        FieldType::Object => "object".to_owned(),
        FieldType::Ref => {
            if fspec.target_types.is_empty() {
                "entry reference".to_owned()
            } else {
                format!("entry reference ({})", fspec.target_types.join(" | "))
            }
        }
        FieldType::RefList => {
            if fspec.target_types.is_empty() {
                "list of entry references".to_owned()
            } else {
                format!(
                    "list of entry references ({})",
                    fspec.target_types.join(" | ")
                )
            }
        }
        FieldType::Any => "any JSON value".to_owned(),
    }
}

fn is_valid_iso_date_or_rfc3339(raw: &str) -> bool {
    let trimmed = raw.trim();
    if DateTime::parse_from_rfc3339(trimmed).is_ok() {
        return true;
    }
    let bytes = trimmed.as_bytes();
    let strict_ymd = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    strict_ymd && NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").is_ok()
}

/// Validates a value recursively against `FieldSpec` (scalar types, `select`, `object.properties`, `list.items`).
pub(crate) fn validate_field_recursive(
    path: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
    permissive: bool,
    violations: &mut Vec<FieldViolation>,
) {
    if fspec.unknown_type_name.is_some() {
        return;
    }
    match fspec.field_type {
        FieldType::Object => {
            let Some(map) = val.as_object() else {
                violations.push(FieldViolation {
                    field: path.to_owned(),
                    message: "expected mapping object".to_owned(),
                    expected: Some("object".to_owned()),
                    actual: Some(val.to_string()),
                });
                return;
            };
            if !fspec.properties.is_empty() {
                validate_object_properties(path, &fspec.properties, map, permissive, violations);
            }
        }
        FieldType::List => {
            let Some(arr) = val.as_array() else {
                violations.push(FieldViolation {
                    field: path.to_owned(),
                    message: "expected list".to_owned(),
                    expected: Some("array".to_owned()),
                    actual: Some(val.to_string()),
                });
                return;
            };
            if let Some(item_spec) = &fspec.items {
                let item_as_field = item_spec_as_field_spec(item_spec);
                for (idx, item_val) in arr.iter().enumerate() {
                    let item_path = format!("{path}[{idx}]");
                    validate_field_recursive(
                        &item_path,
                        &item_as_field,
                        item_val,
                        permissive,
                        violations,
                    );
                }
            } else if !fspec.options.is_empty() {
                for (idx, item_val) in arr.iter().enumerate() {
                    let item_path = format!("{path}[{idx}]");
                    match item_val.as_str() {
                        Some(s) if fspec.options.iter().any(|opt| opt == s) => {}
                        Some(s) => violations.push(FieldViolation {
                            field: item_path,
                            message: format!("invalid multi-select option '{s}'"),
                            expected: Some(fspec.options.join(" | ")),
                            actual: Some(s.to_owned()),
                        }),
                        None => violations.push(FieldViolation {
                            field: item_path,
                            message: "multi-select item must be a string".to_owned(),
                            expected: Some(fspec.options.join(" | ")),
                            actual: Some(item_val.to_string()),
                        }),
                    }
                }
            }
        }
        FieldType::Select
        | FieldType::Sequence
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::RefList
        | FieldType::Text
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Ref => {
            if let Some(v) = check_scalar_or_ref_value(path, fspec, val) {
                violations.push(v);
            }
        }
        FieldType::Any => {}
    }
}

fn validate_object_properties(
    prefix: &str,
    properties: &BTreeMap<String, FieldSpec>,
    map: &serde_json::Map<String, serde_json::Value>,
    permissive: bool,
    violations: &mut Vec<FieldViolation>,
) {
    if !permissive {
        let allowed = properties.keys().cloned().collect::<Vec<_>>().join(", ");
        for key in map.keys() {
            if !properties.contains_key(key) {
                violations.push(FieldViolation {
                    field: format!("{prefix}.{key}"),
                    message: format!("undeclared nested field on '{prefix}'"),
                    expected: Some(allowed.clone()),
                    actual: Some(key.clone()),
                });
            }
        }
    }
    for (prop_name, prop_spec) in properties {
        let sub_path = format!("{prefix}.{prop_name}");
        match map.get(prop_name) {
            None | Some(serde_json::Value::Null) => {
                if prop_spec.required {
                    violations.push(FieldViolation {
                        field: sub_path,
                        message: "missing required field".to_owned(),
                        expected: Some(expected_type_hint(prop_spec)),
                        actual: None,
                    });
                }
            }
            Some(sub_val) => {
                validate_field_recursive(&sub_path, prop_spec, sub_val, permissive, violations);
            }
        }
    }
}

fn item_spec_as_field_spec(item: &FieldItemSpec) -> FieldSpec {
    FieldSpec {
        field_type: item.item_type,
        required: false,
        detail: false,
        options: item.options.clone(),
        default: None,
        format: None,
        items: item.items.clone(),
        properties: item.properties.clone(),
        target_types: item.target_types.clone(),
        inverse: None,
        extra: BTreeMap::new(),
        unknown_type_name: None,
    }
}

fn check_scalar_or_ref_value(
    fname: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
) -> Option<FieldViolation> {
    if fspec.unknown_type_name.is_some() {
        return None;
    }
    match fspec.field_type {
        FieldType::Select => {
            let scalar_owned = match val {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                serde_json::Value::Null
                | serde_json::Value::Array(_)
                | serde_json::Value::Object(_) => {
                    return Some(FieldViolation {
                        field: fname.to_owned(),
                        message: "select field must be a scalar string, number, or boolean"
                            .to_owned(),
                        expected: Some(fspec.options.join(" | ")),
                        actual: Some(val.to_string()),
                    });
                }
            };
            if !fspec.options.iter().any(|opt| opt == &scalar_owned) {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: format!("invalid select option '{scalar_owned}'"),
                    expected: Some(fspec.options.join(" | ")),
                    actual: Some(scalar_owned),
                });
            }
            None
        }
        FieldType::Sequence => (!val.is_string()).then(|| FieldViolation {
            field: fname.to_owned(),
            message: "sequence field must be stored as a quoted string (e.g. \"0001\")".to_owned(),
            expected: Some("string".to_owned()),
            actual: Some(val.to_string()),
        }),
        FieldType::Number => (!val.is_number()).then(|| FieldViolation {
            field: fname.to_owned(),
            message: "expected number".to_owned(),
            expected: Some("number".to_owned()),
            actual: Some(val.to_string()),
        }),
        FieldType::Boolean => (!val.is_boolean()).then(|| FieldViolation {
            field: fname.to_owned(),
            message: "expected boolean".to_owned(),
            expected: Some("boolean".to_owned()),
            actual: Some(val.to_string()),
        }),
        FieldType::RefList => {
            let Some(arr) = val.as_array() else {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: "expected list".to_owned(),
                    expected: Some("array".to_owned()),
                    actual: Some(val.to_string()),
                });
            };
            for (idx, elem) in arr.iter().enumerate() {
                if !elem.is_string() {
                    return Some(FieldViolation {
                        field: format!("{fname}[{idx}]"),
                        message: "expected string reference".to_owned(),
                        expected: Some("string".to_owned()),
                        actual: Some(elem.to_string()),
                    });
                }
            }
            None
        }
        FieldType::Date => {
            let Some(s) = val.as_str() else {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: "expected ISO-8601 date string".to_owned(),
                    expected: Some("YYYY-MM-DD (or RFC3339 timestamp)".to_owned()),
                    actual: Some(val.to_string()),
                });
            };
            if !is_valid_iso_date_or_rfc3339(s) {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: format!("invalid date '{s}'"),
                    expected: Some("YYYY-MM-DD (or RFC3339 timestamp)".to_owned()),
                    actual: Some(s.to_owned()),
                });
            }
            None
        }
        FieldType::Text | FieldType::Timestamp | FieldType::Ref => {
            (!val.is_string()).then(|| FieldViolation {
                field: fname.to_owned(),
                message: "expected string".to_owned(),
                expected: Some("string".to_owned()),
                actual: Some(val.to_string()),
            })
        }
        FieldType::List | FieldType::Object | FieldType::Any => None,
    }
}

/// Validates declarative `state_machine.state_requirements` for the entry's current/target state.
pub(crate) fn validate_state_requirements(
    tspec: &TypeSpec,
    fields: &BTreeMap<String, serde_json::Value>,
    violations: &mut Vec<FieldViolation>,
) {
    validate_state_requirements_scoped(tspec, fields, None, violations);
}

/// Validates declarative `state_machine.state_requirements`, optionally scoped to touched fields on `patch`.
pub(crate) fn validate_state_requirements_scoped(
    tspec: &TypeSpec,
    fields: &BTreeMap<String, serde_json::Value>,
    touched_fields: Option<&BTreeSet<String>>,
    violations: &mut Vec<FieldViolation>,
) {
    let Some(sm) = &tspec.state_machine else {
        return;
    };
    if sm.state_requirements.is_empty() {
        return;
    }
    let Some(current_state) = fields.get(&sm.field).and_then(serde_json::Value::as_str) else {
        return;
    };
    let Some(reqs) = sm.state_requirements.get(current_state) else {
        return;
    };
    let state_touched = touched_fields.is_none_or(|t| t.contains(&sm.field));
    for req in reqs {
        if let Some(touched) = touched_fields {
            let req_root = req.path.split('.').next().map(str::trim).unwrap_or("");
            if !state_touched && !touched.contains(req_root) {
                continue;
            }
        }
        let resolved = resolve_dotted_path(fields, &req.path);
        if !req.any_item_matches.is_empty() {
            let matched = resolved
                .and_then(serde_json::Value::as_array)
                .is_some_and(|arr| {
                    arr.iter()
                        .any(|item| matches_item_criteria(item, &req.any_item_matches))
                });
            if !matched {
                let criteria = format_criteria(&req.any_item_matches);
                violations.push(FieldViolation {
                    field: req.path.clone(),
                    message: req.message.clone().unwrap_or_else(|| {
                        format!(
                            "state '{current_state}' requires an item in '{}' matching {{{criteria}}}",
                            req.path
                        )
                    }),
                    expected: Some(format!("array item matching {{{criteria}}}")),
                    actual: resolved.map(ToString::to_string),
                });
            }
        } else {
            let ok = resolved.is_some_and(|v| {
                if req.non_empty {
                    is_non_empty_json_value(v)
                } else {
                    !v.is_null()
                }
            });
            if !ok {
                violations.push(FieldViolation {
                    field: req.path.clone(),
                    message: req
                        .message
                        .clone()
                        .unwrap_or_else(|| format!("required for state '{current_state}'")),
                    expected: Some(if req.non_empty {
                        format!("non-empty value for state '{current_state}'")
                    } else {
                        format!("present value for state '{current_state}'")
                    }),
                    actual: resolved.map(ToString::to_string),
                });
            }
        }
    }
}

pub(crate) fn resolve_dotted_path<'a>(
    fields: &'a BTreeMap<String, serde_json::Value>,
    path: &str,
) -> Option<&'a serde_json::Value> {
    let mut parts = path.split('.').map(str::trim);
    let first = parts.next().filter(|s| !s.is_empty())?;
    let mut current = fields.get(first)?;
    for seg in parts {
        if seg.is_empty() {
            return None;
        }
        current = current.as_object()?.get(seg)?;
    }
    Some(current)
}

fn is_non_empty_json_value(val: &serde_json::Value) -> bool {
    match val {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => true,
        serde_json::Value::String(s) => !s.trim().is_empty(),
        serde_json::Value::Array(arr) => !arr.is_empty(),
        serde_json::Value::Object(map) => !map.is_empty(),
    }
}

fn matches_item_criteria(
    item: &serde_json::Value,
    criteria: &BTreeMap<String, serde_json::Value>,
) -> bool {
    let Some(obj) = item.as_object() else {
        return false;
    };
    criteria
        .iter()
        .all(|(k, expected)| obj.get(k) == Some(expected))
}

fn format_criteria(criteria: &BTreeMap<String, serde_json::Value>) -> String {
    criteria
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn is_entry_settled(
    tspec: &TypeSpec,
    dedupe: &DedupeSpec,
    fields: &BTreeMap<String, serde_json::Value>,
) -> bool {
    let state_field = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let settled = dedupe.effective_settled_states(tspec.state_machine.as_ref());
    fields
        .get(state_field)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|st| settled.iter().any(|s| s.eq_ignore_ascii_case(st)))
}

fn extract_open_dedupe_key<'a>(
    tspec: &TypeSpec,
    dedupe: &DedupeSpec,
    fields: &'a BTreeMap<String, serde_json::Value>,
) -> Option<&'a serde_json::Value> {
    if is_entry_settled(tspec, dedupe, fields) {
        return None;
    }
    let val = resolve_dotted_path(fields, &dedupe.path)?;
    match val {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) if s.trim().is_empty() => None,
        serde_json::Value::Array(arr) if arr.is_empty() => None,
        serde_json::Value::Object(map) if map.is_empty() => None,
        serde_json::Value::String(_)
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => Some(val),
    }
}

/// Enforces `TypeSpec.unique_while_open` under `KbWriteLock` against existing non-settled entries.
pub(crate) fn check_unique_while_open(
    handle: &KbHandle,
    index: &SqliteIndex,
    entry_type: &str,
    entry_id: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> Result<(), FesError> {
    let Some(tspec) = handle.schema().get_type_spec(entry_type) else {
        return Ok(());
    };
    let Some(dedupe) = &tspec.unique_while_open else {
        return Ok(());
    };
    let Some(candidate_key) = extract_open_dedupe_key(tspec, dedupe, fields) else {
        return Ok(());
    };
    let spellings = handle.schema().type_and_aliases(entry_type);
    let type_names: Vec<&str> = if spellings.is_empty() {
        vec![entry_type]
    } else {
        spellings
    };
    let mut rows = Vec::new();
    for ty in type_names {
        rows.extend(index.list_entries_fields_by_type(handle.name(), ty)?);
    }
    for (existing_id, _rel_path, fields_json) in rows {
        if existing_id == entry_id {
            continue;
        }
        let Ok(existing_fields) =
            serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&fields_json)
        else {
            continue;
        };
        if let Some(existing_key) = extract_open_dedupe_key(tspec, dedupe, &existing_fields) {
            if existing_key == candidate_key {
                let conflict_msg = format!(
                    "open {entry_type} '{existing_id}' already holds {} = {candidate_key}",
                    dedupe.path
                );
                return Err(FesError::new(ErrorCode::Conflict, conflict_msg.clone())
                    .with_retryable(false)
                    .with_violation(FieldViolation {
                        field: dedupe.path.clone(),
                        message: conflict_msg,
                        expected: Some("unique open value".to_owned()),
                        actual: Some(existing_id.clone()),
                    })
                    .with_suggestion(format!(
                        "Reuse or settle '{}:{existing_id}' before creating or reopening another entry with {} = {candidate_key}.",
                        handle.name(),
                        dedupe.path
                    )));
            }
        }
    }
    Ok(())
}

/// Detects duplicate active `unique_while_open` keys across existing entries during `fes lint`.
pub(crate) fn lint_kb_unique_while_open(
    handle: &KbHandle,
    index: &SqliteIndex,
    findings: &mut Vec<LintFinding>,
) -> Result<(), FesError> {
    for (type_name, tspec) in &handle.schema().types {
        let Some(dedupe) = &tspec.unique_while_open else {
            continue;
        };
        let mut by_key: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for spelling in handle.schema().type_and_aliases(type_name) {
            for (eid, rel_path, fields_json) in
                index.list_entries_fields_by_type(handle.name(), spelling)?
            {
                let Ok(fields) =
                    serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&fields_json)
                else {
                    continue;
                };
                let Some(key_val) = extract_open_dedupe_key(tspec, dedupe, &fields) else {
                    continue;
                };
                if let Ok(canon) = serde_json::to_string(key_val) {
                    by_key.entry(canon).or_default().push((eid, rel_path));
                }
            }
        }
        for (key_canon, entries) in by_key {
            if entries.len() < 2 {
                continue;
            }
            let all_ids: Vec<&str> = entries.iter().map(|(id, _)| id.as_str()).collect();
            for (eid, rel_path) in &entries {
                let others: Vec<&str> = all_ids
                    .iter()
                    .copied()
                    .filter(|other| *other != eid.as_str())
                    .collect();
                findings.push(LintFinding::new(
                    handle.name(),
                    Some(eid.clone()),
                    rel_path.clone(),
                    LintSeverity::Error,
                    "duplicate_dedupe_key",
                    format!(
                        "open {type_name} shares {} = {key_canon} with: {}",
                        dedupe.path,
                        others.join(", ")
                    ),
                ));
            }
        }
    }
    Ok(())
}
