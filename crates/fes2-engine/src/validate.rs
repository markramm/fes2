use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{
    EntryId, ErrorCode, FesError, FieldSpec, FieldType, FieldViolation, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use std::collections::BTreeMap;

/// Validates entry frontmatter fields against universal base fields and `TypeSpec` (ADR-0002).
pub fn validate_entry_fields(
    handle: &KbHandle,
    entry_type: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> Result<(), FesError> {
    let Some(tspec) = handle.schema().types.get(entry_type) else {
        let valid_types: Vec<String> = handle.schema().types.keys().cloned().collect();
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!(
                "unknown entry type '{entry_type}' in KB '{}'",
                handle.name()
            ),
        )
        .with_did_you_mean(valid_types));
    };

    let mut violations = Vec::new();
    for req_base in UNIVERSAL_REQUIRED_FIELDS {
        let present = fields
            .get(*req_base)
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !present {
            violations.push(FieldViolation {
                field: (*req_base).to_owned(),
                message: "missing universal required field".to_owned(),
                expected: Some("non-empty string".to_owned()),
                actual: None,
            });
        }
    }

    for key in fields.keys() {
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
        match fields.get(fname) {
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
            Some(val) => {
                if let Some(v) = check_field_value(fname, fspec, val) {
                    violations.push(v);
                }
            }
        }
    }

    if !violations.is_empty() {
        let summary = violations
            .iter()
            .map(|v| format!("{}: {}", v.field, v.message))
            .collect::<Vec<_>>()
            .join("; ");
        let mut err = FesError::new(
            ErrorCode::ValidationFailed,
            format!("schema validation failed for type '{entry_type}': {summary}"),
        );
        for v in violations {
            err = err.with_violation(v);
        }
        return Err(err);
    }
    Ok(())
}

fn check_field_value(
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
        FieldType::Sequence => {
            if !val.is_string() {
                return Some(FieldViolation {
                    field: fname.to_owned(),
                    message: "sequence field must be stored as a quoted string (e.g. \"0001\")"
                        .to_owned(),
                    expected: Some("string".to_owned()),
                    actual: Some(val.to_string()),
                });
            }
            None
        }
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
        FieldType::List | FieldType::RefList => (!val.is_array()).then(|| FieldViolation {
            field: fname.to_owned(),
            message: "expected list".to_owned(),
            expected: Some("array".to_owned()),
            actual: Some(val.to_string()),
        }),
        FieldType::Text | FieldType::Date | FieldType::Timestamp | FieldType::Ref => {
            (!val.is_string()).then(|| FieldViolation {
                field: fname.to_owned(),
                message: "expected string".to_owned(),
                expected: Some("string".to_owned()),
                actual: Some(val.to_string()),
            })
        }
        FieldType::Object => (!val.is_object()).then(|| FieldViolation {
            field: fname.to_owned(),
            message: "expected mapping object".to_owned(),
            expected: Some("object".to_owned()),
            actual: Some(val.to_string()),
        }),
    }
}

/// Validates directed `state_machine` transition rules when a state field changes on `patch`.
pub fn validate_state_transition(
    tspec: &TypeSpec,
    before_fields: &BTreeMap<String, serde_json::Value>,
    after_fields: &BTreeMap<String, serde_json::Value>,
    reason: Option<&str>,
) -> Result<(), FesError> {
    let Some(sm) = &tspec.state_machine else {
        return Ok(());
    };
    let before = before_fields
        .get(&sm.field)
        .and_then(serde_json::Value::as_str);
    let after = after_fields
        .get(&sm.field)
        .and_then(serde_json::Value::as_str);
    let (Some(from_s), Some(to_s)) = (before, after) else {
        return Ok(());
    };
    if from_s == to_s || sm.transitions.is_empty() {
        return Ok(());
    }
    let matching_rule = sm
        .transitions
        .iter()
        .find(|r| r.from == from_s && r.to.iter().any(|t| t == to_s));

    let Some(rule) = matching_rule else {
        let allowed: Vec<String> = sm
            .transitions
            .iter()
            .filter(|r| r.from == from_s)
            .flat_map(|r| r.to.iter().cloned())
            .collect();
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "transition '{}' -> '{}' on field '{}' is not permitted",
                from_s, to_s, sm.field
            ),
        )
        .with_suggestion(format!(
            "Allowed transitions from '{from_s}': [{}]",
            allowed.join(", ")
        )));
    };

    if rule.reason_required && reason.filter(|r| !r.trim().is_empty()).is_none() {
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!("transition '{from_s}' -> '{to_s}' requires a non-empty --reason explanation"),
        ));
    }
    Ok(())
}

/// Allocates defaults and sequence numbers, computes ID and relative path for `create`.
pub fn prepare_new_entry(
    handle: &KbHandle,
    index: &SqliteIndex,
    entry_type: &str,
    explicit_id: Option<&str>,
    title: &str,
    input_fields: &BTreeMap<String, serde_json::Value>,
) -> Result<(EntryId, String, BTreeMap<String, serde_json::Value>), FesError> {
    let Some(tspec) = handle.schema().types.get(entry_type) else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("unknown entry type '{entry_type}'"),
        )
        .with_did_you_mean(handle.schema().types.keys().cloned().collect()));
    };

    let mut fields = coerce_fields_for_type(tspec, input_fields);
    for (fname, fspec) in &tspec.fields {
        if !fields.contains_key(fname) {
            if let Some(def) = &fspec.default {
                fields.insert(fname.clone(), def.clone());
            } else if matches!(fspec.field_type, FieldType::Sequence) {
                let next_seq =
                    allocate_next_sequence(index, handle.name(), entry_type, fname, fspec)?;
                fields.insert(fname.clone(), serde_json::Value::String(next_seq));
            }
        }
    }

    let slug = EntryId::slugify(title);
    let resolved_id_str = if let Some(raw_id) = explicit_id {
        raw_id.to_owned()
    } else if let Some(id_tmpl) = &tspec.id_template {
        expand_template(id_tmpl, &slug, &fields)
    } else {
        slug.clone()
    };
    let eid = EntryId::parse(&resolved_id_str)?;

    if index.entry_exists(handle.name(), eid.as_str()) {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!("entry '{}' already exists in KB '{}'", eid, handle.name()),
        ));
    }

    let path_tmpl = tspec.default_path.as_deref().unwrap_or("{id}.md");
    let mut rel_path = expand_template(path_tmpl, &slug, &fields).replace("{id}", eid.as_str());
    if !rel_path.ends_with(".md") {
        rel_path.push_str(".md");
    }

    Ok((eid, rel_path, fields))
}

/// Coerces single scalar CLI values into 1-element arrays for `list` / `ref_list` fields (`-f depends_on=x`).
pub fn coerce_fields_for_type(
    tspec: &TypeSpec,
    input: &BTreeMap<String, serde_json::Value>,
) -> BTreeMap<String, serde_json::Value> {
    let mut out = input.clone();
    for (k, v) in &mut out {
        if matches!(k.as_str(), "tags" | "aliases") && !v.is_array() && !v.is_null() {
            let single = v.clone();
            *v = serde_json::Value::Array(vec![single]);
            continue;
        }
        let Some(fspec) = tspec.fields.get(k) else {
            continue;
        };
        match fspec.field_type {
            FieldType::List | FieldType::RefList if !v.is_array() && !v.is_null() => {
                let single = v.clone();
                *v = serde_json::Value::Array(vec![single]);
            }
            FieldType::Sequence | FieldType::Text | FieldType::Select | FieldType::Date => {
                if let Some(n) = v.as_i64() {
                    *v = serde_json::Value::String(n.to_string());
                } else if let Some(b) = v.as_bool() {
                    *v = serde_json::Value::String(b.to_string());
                }
            }
            FieldType::Number
            | FieldType::Boolean
            | FieldType::Timestamp
            | FieldType::List
            | FieldType::Object
            | FieldType::Ref
            | FieldType::RefList => {}
        }
    }
    out
}

fn allocate_next_sequence(
    index: &SqliteIndex,
    kb: &str,
    entry_type: &str,
    field_name: &str,
    fspec: &FieldSpec,
) -> Result<String, FesError> {
    let max_num = index.max_sequence_value(kb, entry_type, field_name)?;
    let next = max_num + 1;
    let width = fspec
        .format
        .as_deref()
        .and_then(|fmt| fmt.strip_prefix("{:0")?.strip_suffix('}'))
        .and_then(|w| w.parse::<usize>().ok())
        .unwrap_or(4);
    Ok(format!("{next:0width$}"))
}

fn expand_template(tmpl: &str, slug: &str, fields: &BTreeMap<String, serde_json::Value>) -> String {
    let mut out = tmpl.replace("{slug}", slug);
    for (k, v) in fields {
        if let Some(s) = v.as_str() {
            out = out.replace(&format!("{{{k}}}"), s);
        }
    }
    out
}
