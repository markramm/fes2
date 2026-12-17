use crate::library::KbHandle;
use crate::validate::build_validation_error;
use crate::validate_state_rules::{
    expected_type_hint, validate_field_recursive, validate_state_requirements_scoped,
};
use fes2_model::{
    ErrorCode, FesError, FieldViolation, PatchOp, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct PatchValidationInput<'a> {
    pub handle: &'a KbHandle,
    pub before_type: &'a str,
    pub entry_type: &'a str,
    pub before_fields: &'a BTreeMap<String, serde_json::Value>,
    pub after_fields: &'a BTreeMap<String, serde_json::Value>,
    pub ops: &'a [PatchOp],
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
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => {}
        }
    }
    (touched, written)
}

fn validate_touched_universal_fields(
    after_fields: &BTreeMap<String, serde_json::Value>,
    touched_fields: &BTreeSet<String>,
    violations: &mut Vec<FieldViolation>,
) {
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

    if touched_fields.contains("summary") {
        if let Some(val) = after_fields.get("summary") {
            if !val.is_null() && !val.is_string() {
                violations.push(FieldViolation {
                    field: "summary".to_owned(),
                    message: "expected string".to_owned(),
                    expected: Some("string".to_owned()),
                    actual: Some(val.to_string()),
                });
            }
        }
    }

    for list_field in ["tags", "aliases"] {
        if !touched_fields.contains(list_field) {
            continue;
        }
        let Some(val) = after_fields.get(list_field) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        let Some(arr) = val.as_array() else {
            violations.push(FieldViolation {
                field: list_field.to_owned(),
                message: "expected list of strings".to_owned(),
                expected: Some("array of strings".to_owned()),
                actual: Some(val.to_string()),
            });
            continue;
        };
        for (idx, elem) in arr.iter().enumerate() {
            if !elem.is_string() {
                violations.push(FieldViolation {
                    field: format!("{list_field}[{idx}]"),
                    message: "expected string".to_owned(),
                    expected: Some("string".to_owned()),
                    actual: Some(elem.to_string()),
                });
            }
        }
    }
}

fn check_state_field_not_cleared(
    tspec: &TypeSpec,
    before_fields: &BTreeMap<String, serde_json::Value>,
    after_fields: &BTreeMap<String, serde_json::Value>,
    touched_fields: &BTreeSet<String>,
    violations: &mut Vec<FieldViolation>,
) {
    let Some(sm) = &tspec.state_machine else {
        return;
    };
    if !touched_fields.contains(&sm.field) {
        return;
    }
    let had_state = before_fields
        .get(&sm.field)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let has_after_state = after_fields
        .get(&sm.field)
        .and_then(serde_json::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    if had_state && !has_after_state {
        violations.push(FieldViolation {
            field: sm.field.clone(),
            message: "cannot unset or clear state_machine field while entry holds a state"
                .to_owned(),
            expected: Some(sm.states.join(" | ")),
            actual: after_fields.get(&sm.field).map(ToString::to_string),
        });
    }
}

/// Validates caller-touched frontmatter fields on `patch`, allowing untouched pre-existing
/// legacy/undeclared fields or legacy types on disk without failing the whole-entry validator.
pub fn validate_patch_fields(input: &PatchValidationInput<'_>) -> Result<(), FesError> {
    let (touched_fields, written_fields) = collect_patch_field_sets(input.ops);
    let mut violations = Vec::new();
    validate_touched_universal_fields(input.after_fields, &touched_fields, &mut violations);

    let Some(tspec) = input.handle.schema().types.get(input.entry_type) else {
        if touched_fields.contains("type") {
            let valid_types: Vec<String> = input.handle.schema().types.keys().cloned().collect();
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "unknown entry type '{}' in KB '{}'",
                    input.entry_type,
                    input.handle.name()
                ),
            )
            .with_did_you_mean(valid_types));
        }
        return if violations.is_empty() {
            Ok(())
        } else {
            Err(build_validation_error(input.entry_type, violations))
        };
    };

    for key in &written_fields {
        if !input.after_fields.contains_key(key) {
            continue;
        }
        let is_universal = UNIVERSAL_REQUIRED_FIELDS.contains(&key.as_str())
            || UNIVERSAL_OPTIONAL_FIELDS.contains(&key.as_str());
        if !is_universal && !tspec.fields.contains_key(key) {
            violations.push(FieldViolation {
                field: key.clone(),
                message: format!("undeclared field on type '{}'", input.entry_type),
                expected: Some(tspec.fields.keys().cloned().collect::<Vec<_>>().join(", ")),
                actual: Some(key.clone()),
            });
        }
    }

    let retyped_into_declared =
        touched_fields.contains("type") && input.before_type != input.entry_type;

    for (fname, fspec) in &tspec.fields {
        if !retyped_into_declared && !touched_fields.contains(fname) {
            continue;
        }
        match input.after_fields.get(fname) {
            None | Some(serde_json::Value::Null) => {
                if fspec.required {
                    violations.push(FieldViolation {
                        field: fname.clone(),
                        message: "missing required field".to_owned(),
                        expected: Some(expected_type_hint(fspec)),
                        actual: None,
                    });
                }
            }
            Some(val) => validate_field_recursive(fname, fspec, val, false, &mut violations),
        }
    }

    check_state_field_not_cleared(
        tspec,
        input.before_fields,
        input.after_fields,
        &touched_fields,
        &mut violations,
    );

    let scoped_touched = if retyped_into_declared {
        None
    } else {
        Some(&touched_fields)
    };
    validate_state_requirements_scoped(tspec, input.after_fields, scoped_touched, &mut violations);

    if !violations.is_empty() {
        return Err(build_validation_error(input.entry_type, violations));
    }
    Ok(())
}
