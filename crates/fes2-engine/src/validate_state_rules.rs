use crate::library::KbHandle;
use crate::validate::build_validation_error;
use fes2_index::SqliteIndex;
use fes2_model::{
    DedupeSpec, ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType, FieldViolation,
    LintFinding, LintSeverity, PatchOp, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
};
use std::collections::{BTreeMap, BTreeSet};

/// Validates a value recursively against `FieldSpec` (scalar types, `select`, `object.properties`, `list.items`).
pub(crate) fn validate_field_recursive(
    path: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
    permissive: bool,
    violations: &mut Vec<FieldViolation>,
) {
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
                        expected: Some(format!("{:?}", prop_spec.field_type)),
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
        options: item.options.clone(),
        default: None,
        format: None,
        items: item.items.clone(),
        properties: item.properties.clone(),
        target_types: item.target_types.clone(),
        inverse: None,
    }
}

fn check_scalar_or_ref_value(
    fname: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
) -> Option<FieldViolation> {
    match fspec.field_type {
        FieldType::Select => {
            let Some(s) = val.as_str() else {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: "select field must be a string".to_owned(),
                    expected: Some(fspec.options.join(" | ")),
                    actual: Some(val.to_string()),
                });
            };
            if !fspec.options.iter().any(|opt| opt == s) {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: format!("invalid select option '{s}'"),
                    expected: Some(fspec.options.join(" | ")),
                    actual: Some(s.to_owned()),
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
        FieldType::Text | FieldType::Date | FieldType::Timestamp | FieldType::Ref => {
            (!val.is_string()).then(|| FieldViolation {
                field: fname.to_owned(),
                message: "expected string".to_owned(),
                expected: Some("string".to_owned()),
                actual: Some(val.to_string()),
            })
        }
        FieldType::List | FieldType::Object => None,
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
        .is_some_and(|st| settled.iter().any(|s| s == st))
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
    let Some(tspec) = handle.schema().types.get(entry_type) else {
        return Ok(());
    };
    let Some(dedupe) = &tspec.unique_while_open else {
        return Ok(());
    };
    let Some(candidate_key) = extract_open_dedupe_key(tspec, dedupe, fields) else {
        return Ok(());
    };
    let rows = index.list_entries_fields_by_type(handle.name(), entry_type)?;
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
        for (eid, rel_path, fields_json) in
            index.list_entries_fields_by_type(handle.name(), type_name)?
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

fn collect_patch_field_sets(ops: &[PatchOp]) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut touched = BTreeSet::new();
    let mut written = BTreeSet::new();
    for op in ops {
        match op {
            PatchOp::Set { field, .. } | PatchOp::Append { field, .. } => {
                touched.insert(field.clone());
                written.insert(field.clone());
            }
            PatchOp::Remove { field, .. } | PatchOp::Unset { field } => {
                touched.insert(field.clone());
            }
            PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. } => {}
        }
    }
    (touched, written)
}

/// Validates only caller-touched frontmatter fields on `patch`, allowing pre-existing untouched
/// legacy/undeclared fields or legacy types on disk without failing the whole-entry validator.
pub fn validate_patch_fields(
    handle: &KbHandle,
    entry_type: &str,
    after_fields: &BTreeMap<String, serde_json::Value>,
    ops: &[PatchOp],
) -> Result<(), FesError> {
    let (touched_fields, written_fields) = collect_patch_field_sets(ops);
    let mut violations = Vec::new();
    for req_base in UNIVERSAL_REQUIRED_FIELDS {
        if !touched_fields.contains(*req_base) {
            continue;
        }
        let present = after_fields
            .get(*req_base)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !present {
            violations.push(FieldViolation {
                field: (*req_base).to_owned(),
                message: "missing universal required field".to_owned(),
                expected: Some("non-empty string".to_owned()),
                actual: after_fields.get(*req_base).map(ToString::to_string),
            });
        }
    }

    let Some(tspec) = handle.schema().types.get(entry_type) else {
        if touched_fields.contains("type") {
            let valid_types: Vec<String> = handle.schema().types.keys().cloned().collect();
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "unknown entry type '{entry_type}' in KB '{}'",
                    handle.name()
                ),
            )
            .with_did_you_mean(valid_types));
        }
        return if violations.is_empty() {
            Ok(())
        } else {
            Err(build_validation_error(entry_type, violations))
        };
    };

    for key in &written_fields {
        if !after_fields.contains_key(key) {
            continue;
        }
        let is_universal = UNIVERSAL_REQUIRED_FIELDS.contains(&key.as_str())
            || UNIVERSAL_OPTIONAL_FIELDS.contains(&key.as_str());
        if !is_universal && !tspec.fields.contains_key(key) {
            violations.push(FieldViolation {
                field: key.clone(),
                message: format!("undeclared field on type '{entry_type}'"),
                expected: Some(tspec.fields.keys().cloned().collect::<Vec<_>>().join(", ")),
                actual: Some(key.clone()),
            });
        }
    }

    for (fname, fspec) in &tspec.fields {
        if !touched_fields.contains(fname) {
            continue;
        }
        match after_fields.get(fname) {
            None | Some(serde_json::Value::Null) => {
                if fspec.required {
                    violations.push(FieldViolation {
                        field: fname.clone(),
                        message: "missing required field".to_owned(),
                        expected: Some(format!("{:?}", fspec.field_type)),
                        actual: None,
                    });
                }
            }
            Some(val) => validate_field_recursive(fname, fspec, val, false, &mut violations),
        }
    }

    validate_state_requirements_scoped(tspec, after_fields, Some(&touched_fields), &mut violations);
    if !violations.is_empty() {
        return Err(build_validation_error(entry_type, violations));
    }
    Ok(())
}
