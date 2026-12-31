//! Checks entry fields, ids and state transitions against the KB schema before a write.

pub(crate) mod patch;
pub(crate) mod state_rules;

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::validate::patch::{expand_path_template, expand_template};
pub use crate::validate::patch::{validate_patch_fields, PatchValidationInput};
use crate::validate::state_rules::{
    expected_type_hint, validate_field_recursive, validate_state_requirements,
};
use fes2_index::SqliteIndex;
use fes2_model::{
    split_entry_ref, Capability, EntryId, ErrorCode, FesError, FieldItemSpec, FieldSpec, FieldType,
    FieldViolation, ReadScope, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use std::collections::BTreeMap;

pub struct LintValidationContext<'a> {
    pub scoped: &'a ScopedLibrary<'a>,
    pub handle: &'a KbHandle,
    pub index: &'a SqliteIndex,
    pub scope: &'a ReadScope,
    pub permissive: bool,
}

/// Validates entry frontmatter fields against universal base fields and `TypeSpec` (ADR-0002).
pub fn validate_entry_fields(
    handle: &KbHandle,
    entry_type: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> Result<(), FesError> {
    validate_entry_fields_inner(handle, None, entry_type, fields, false)
}

/// Validates entry frontmatter fields for `lint`, supporting `permissive` mode and cross-KB `target_types`.
pub fn validate_entry_fields_for_lint(
    ctx: &LintValidationContext<'_>,
    entry_type: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> Result<(), FesError> {
    validate_entry_fields_inner(ctx.handle, Some(ctx), entry_type, fields, ctx.permissive)
}

pub(crate) fn is_format1_links_field(
    schema: &fes2_model::KbSchema,
    key: &str,
    val: &serde_json::Value,
) -> bool {
    schema.is_format1() && key == "links" && val.is_array()
}

fn allows_implicit_empty_type(schema: &fes2_model::KbSchema) -> bool {
    schema.is_schemaless || (schema.is_format1() && schema.types.is_empty())
}

/// Returns all declared canonical type names and their declared aliases for suggestions.
pub(crate) fn valid_type_names(schema: &fes2_model::KbSchema) -> Vec<String> {
    let mut out = Vec::new();
    for (tname, tspec) in &schema.types {
        out.push(tname.clone());
        out.extend(tspec.aliases.iter().cloned());
    }
    out
}

/// Ensures `id` does not collide with any existing entry in `handle` (exact or case-only).
pub(crate) fn ensure_unique_entry_id(
    handle: &KbHandle,
    index: &SqliteIndex,
    id: &str,
) -> Result<(), FesError> {
    if let Some(existing) = index.entry_exists_case_insensitive(handle.name(), id)? {
        let msg = if existing == id {
            format!("entry '{id}' already exists in KB '{}'", handle.name())
        } else {
            format!(
                "entry '{id}' collides case-insensitively with existing entry '{existing}' in KB '{}'",
                handle.name()
            )
        };
        return Err(FesError::new(ErrorCode::DuplicateId, msg));
    }
    Ok(())
}

fn validate_entry_fields_inner(
    handle: &KbHandle,
    lint_ctx: Option<&LintValidationContext<'_>>,
    entry_type: &str,
    fields: &BTreeMap<String, serde_json::Value>,
    permissive: bool,
) -> Result<(), FesError> {
    let implicit_empty = TypeSpec::default();
    let tspec = match handle.schema().get_type_spec(entry_type) {
        Some(ts) => ts,
        None if allows_implicit_empty_type(handle.schema()) => &implicit_empty,
        None => {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "unknown entry type '{entry_type}' in KB '{}'",
                    handle.name()
                ),
            )
            .with_did_you_mean(valid_type_names(handle.schema())));
        }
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

    let strict = !permissive && handle.schema().is_strict_fields(Some(entry_type));
    if strict {
        for (key, val) in fields {
            let is_universal = UNIVERSAL_REQUIRED_FIELDS.contains(&key.as_str())
                || UNIVERSAL_OPTIONAL_FIELDS.contains(&key.as_str());
            if !is_universal
                && !tspec.fields.contains_key(key)
                && !is_format1_links_field(handle.schema(), key, val)
            {
                violations.push(FieldViolation {
                    field: key.clone(),
                    message: format!("undeclared field on type '{entry_type}'"),
                    expected: Some(tspec.fields.keys().cloned().collect::<Vec<_>>().join(", ")),
                    actual: Some(key.clone()),
                });
            }
        }
    }

    for (fname, fspec) in &tspec.fields {
        match fields.get(fname) {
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
            Some(val) => {
                let before_len = violations.len();
                validate_field_recursive(fname, fspec, val, permissive, &mut violations);
                if violations.len() == before_len {
                    if let Some(ctx) = lint_ctx {
                        check_ref_target_types(ctx, fname, fspec, val, &mut violations)?;
                    }
                }
            }
        }
    }
    validate_state_requirements(tspec, fields, &mut violations);

    if !violations.is_empty() {
        return Err(build_validation_error(entry_type, violations));
    }
    Ok(())
}

pub(crate) fn build_validation_error(
    entry_type: &str,
    violations: Vec<FieldViolation>,
) -> FesError {
    let summary = violations
        .iter()
        .map(|v| match &v.expected {
            Some(exp) if !exp.is_empty() => format!("{}: {} (expected: {exp})", v.field, v.message),
            _ => format!("{}: {}", v.field, v.message),
        })
        .collect::<Vec<_>>()
        .join("; ");
    let mut err = FesError::new(
        ErrorCode::ValidationFailed,
        format!("schema validation failed for type '{entry_type}': {summary}"),
    );
    for v in violations {
        err = err.with_violation(v);
    }
    err
}

fn check_ref_target_types(
    ctx: &LintValidationContext<'_>,
    fname: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
    violations: &mut Vec<FieldViolation>,
) -> Result<(), FesError> {
    match fspec.field_type {
        FieldType::Ref | FieldType::RefList if !fspec.target_types.is_empty() => {
            check_ref_values_against_targets(ctx, fname, &fspec.target_types, val, violations)?;
        }
        FieldType::Object if !fspec.properties.is_empty() => {
            if let Some(obj) = val.as_object() {
                for (prop_name, prop_spec) in &fspec.properties {
                    if let Some(prop_val) = obj.get(prop_name) {
                        if !prop_val.is_null() {
                            check_ref_target_types(
                                ctx,
                                &format!("{fname}.{prop_name}"),
                                prop_spec,
                                prop_val,
                                violations,
                            )?;
                        }
                    }
                }
            }
        }
        FieldType::List => {
            if let (Some(item_spec), Some(arr)) = (&fspec.items, val.as_array()) {
                for (idx, item_val) in arr.iter().enumerate() {
                    if !item_val.is_null() {
                        check_item_ref_target_types(
                            ctx,
                            &format!("{fname}[{idx}]"),
                            item_spec,
                            item_val,
                            violations,
                        )?;
                    }
                }
            }
        }
        FieldType::Text
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Select
        | FieldType::Sequence
        | FieldType::Object
        | FieldType::Ref
        | FieldType::RefList
        | FieldType::Any => {}
    }
    Ok(())
}

fn check_item_ref_target_types(
    ctx: &LintValidationContext<'_>,
    item_path: &str,
    item_spec: &FieldItemSpec,
    val: &serde_json::Value,
    violations: &mut Vec<FieldViolation>,
) -> Result<(), FesError> {
    match item_spec.item_type {
        FieldType::Ref | FieldType::RefList if !item_spec.target_types.is_empty() => {
            check_ref_values_against_targets(
                ctx,
                item_path,
                &item_spec.target_types,
                val,
                violations,
            )?;
        }
        FieldType::Object if !item_spec.properties.is_empty() => {
            if let Some(obj) = val.as_object() {
                for (prop_name, prop_spec) in &item_spec.properties {
                    if let Some(prop_val) = obj.get(prop_name) {
                        if !prop_val.is_null() {
                            check_ref_target_types(
                                ctx,
                                &format!("{item_path}.{prop_name}"),
                                prop_spec,
                                prop_val,
                                violations,
                            )?;
                        }
                    }
                }
            }
        }
        FieldType::List => {
            if let (Some(inner), Some(arr)) = (&item_spec.items, val.as_array()) {
                for (idx, inner_val) in arr.iter().enumerate() {
                    if !inner_val.is_null() {
                        check_item_ref_target_types(
                            ctx,
                            &format!("{item_path}[{idx}]"),
                            inner,
                            inner_val,
                            violations,
                        )?;
                    }
                }
            }
        }
        FieldType::Text
        | FieldType::Number
        | FieldType::Boolean
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Select
        | FieldType::Sequence
        | FieldType::Object
        | FieldType::Ref
        | FieldType::RefList
        | FieldType::Any => {}
    }
    Ok(())
}

pub(crate) fn check_ref_values_against_targets(
    ctx: &LintValidationContext<'_>,
    fname: &str,
    target_types: &[String],
    val: &serde_json::Value,
    violations: &mut Vec<FieldViolation>,
) -> Result<(), FesError> {
    let refs: Vec<&str> = match val {
        serde_json::Value::String(s) => vec![s.as_str()],
        serde_json::Value::Array(arr) => arr.iter().filter_map(serde_json::Value::as_str).collect(),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Object(_) => return Ok(()),
    };
    for raw_ref in refs {
        let (dst_kb_opt, raw_id) = split_entry_ref(raw_ref);
        let target_kb = dst_kb_opt.unwrap_or(ctx.handle.name());
        if !ctx.scope.contains(target_kb) {
            continue;
        }
        let Some(resolved_id) = ctx.index.resolve_link_target(target_kb, raw_id)? else {
            continue;
        };
        let Some(actual_type) = ctx.index.entry_type(target_kb, &resolved_id)? else {
            continue;
        };
        let target_handle = ctx
            .scoped
            .resolve_kb_for(Some(target_kb), Capability::Read)
            .ok();
        let target_declared_ok = target_handle.is_none_or(|h| {
            let s = h.schema();
            s.is_schemaless
                || (s.is_format1() && s.types.is_empty())
                || s.resolve_type_name(&actual_type).is_some()
                || actual_type == "note"
        });
        let actual_canon = target_handle
            .and_then(|h| h.schema().resolve_type_name(&actual_type))
            .unwrap_or(actual_type.as_str());
        let type_allowed = target_declared_ok
            && target_types.iter().any(|allowed| {
                let (allowed_kb, allowed_ty) = match allowed.split_once(':') {
                    Some((k, t)) => (Some(k), t),
                    None => (None, allowed.as_str()),
                };
                if allowed_kb.is_some_and(|k| k != target_kb) {
                    return false;
                }
                let allowed_canon = target_handle
                    .and_then(|h| h.schema().resolve_type_name(allowed_ty))
                    .unwrap_or(allowed_ty);
                allowed_ty == actual_type || allowed_canon == actual_canon
            });
        if !type_allowed {
            violations.push(FieldViolation {
                field: fname.to_owned(),
                message: format!(
                    "target '{raw_ref}' has type '{target_kb}:{actual_type}', expected [{}]",
                    target_types.join(", ")
                ),
                expected: Some(target_types.join(" | ")),
                actual: Some(format!("{target_kb}:{actual_type}")),
            });
        }
    }
    Ok(())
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
    if !sm.states.is_empty() && !sm.states.iter().any(|s| s == from_s) {
        if sm.states.iter().any(|s| s == to_s) {
            return Ok(());
        }
        return Err(FesError::new(
            ErrorCode::TransitionDenied,
            format!(
                "transition '{}' -> '{}' on field '{}' targets undeclared state",
                from_s, to_s, sm.field
            ),
        )
        .with_suggestion(format!("Declared states: [{}]", sm.states.join(", "))));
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
    let implicit_empty = TypeSpec::default();
    let tspec = match handle.schema().get_type_spec(entry_type) {
        Some(ts) => ts,
        None if allows_implicit_empty_type(handle.schema()) => &implicit_empty,
        None => {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("unknown entry type '{entry_type}'"),
            )
            .with_did_you_mean(valid_type_names(handle.schema())));
        }
    };

    let mut fields = coerce_fields_for_type(tspec, input_fields);
    for (fname, fspec) in &tspec.fields {
        if !fields.contains_key(fname) {
            if let Some(def) = &fspec.default {
                fields.insert(fname.clone(), resolve_field_default(fspec, def));
            } else if matches!(fspec.field_type, FieldType::Sequence) {
                let next_seq = allocate_next_sequence(index, handle, entry_type, fname, fspec)?;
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

    ensure_unique_entry_id(handle, index, eid.as_str())?;

    let path_tmpl = tspec.default_path.as_deref().unwrap_or("{id}.md");
    let mut rel_path = expand_path_template(path_tmpl, &slug, eid.as_str(), &fields)?;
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
            | FieldType::RefList
            | FieldType::Any => {}
        }
    }
    out
}

fn allocate_next_sequence(
    index: &SqliteIndex,
    handle: &KbHandle,
    entry_type: &str,
    field_name: &str,
    fspec: &FieldSpec,
) -> Result<String, FesError> {
    let mut max_num = index.max_sequence_value(handle.name(), entry_type, field_name)?;
    for sp in handle.schema().type_and_aliases(entry_type) {
        if sp != entry_type {
            max_num = max_num.max(index.max_sequence_value(handle.name(), sp, field_name)?);
        }
    }
    let next = max_num + 1;
    let width = fspec
        .format
        .as_deref()
        .and_then(|fmt| fmt.strip_prefix("{:0")?.strip_suffix('}'))
        .and_then(|w| w.parse::<usize>().ok())
        .unwrap_or(4);
    Ok(format!("{next:0width$}"))
}

fn resolve_field_default(fspec: &FieldSpec, def: &serde_json::Value) -> serde_json::Value {
    if matches!(fspec.field_type, FieldType::Date)
        && def
            .as_str()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("today"))
    {
        return serde_json::Value::String(chrono::Utc::now().format("%Y-%m-%d").to_string());
    }
    def.clone()
}
