//! Validation for `patch`: checks only the fields the caller touched, checks that link targets
//! exist and have an allowed type, and expands `{slug}` and `{field}` templates.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::validate::state_rules::{
    expected_type_hint, validate_field_recursive, validate_state_requirements_scoped,
};
use crate::validate::{
    build_validation_error, check_ref_values_against_targets, LintValidationContext,
};
use fes2_index::SqliteIndex;
use fes2_model::{
    split_entry_ref, EntryKey, ErrorCode, FesError, FieldType, FieldViolation, PatchOp, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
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

    let schema = input.handle.schema();
    let Some(tspec) = schema.get_type_spec(input.entry_type) else {
        let allows_any_type =
            schema.is_schemaless || (schema.is_format1() && schema.types.is_empty());
        if touched_fields.contains("type") && !allows_any_type {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "unknown entry type '{}' in KB '{}'",
                    input.entry_type,
                    input.handle.name()
                ),
            )
            .with_did_you_mean(crate::validate::valid_type_names(schema)));
        }
        return if violations.is_empty() {
            Ok(())
        } else {
            Err(build_validation_error(input.entry_type, violations))
        };
    };

    if schema.is_strict_fields(Some(input.entry_type)) {
        for key in &written_fields {
            let Some(val) = input.after_fields.get(key) else {
                continue;
            };
            let is_universal = UNIVERSAL_REQUIRED_FIELDS.contains(&key.as_str())
                || UNIVERSAL_OPTIONAL_FIELDS.contains(&key.as_str());
            if !is_universal
                && !tspec.fields.contains_key(key)
                && !crate::validate::is_format1_links_field(schema, key, val)
            {
                violations.push(FieldViolation {
                    field: key.clone(),
                    message: format!("undeclared field on type '{}'", input.entry_type),
                    expected: Some(tspec.fields.keys().cloned().collect::<Vec<_>>().join(", ")),
                    actual: Some(key.clone()),
                });
            }
        }
    }

    let before_canon = schema
        .resolve_type_name(input.before_type)
        .unwrap_or(input.before_type);
    let after_canon = schema
        .resolve_type_name(input.entry_type)
        .unwrap_or(input.entry_type);
    let retyped_into_declared = touched_fields.contains("type") && before_canon != after_canon;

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

enum LinkFieldKind<'a> {
    NotLink,
    TypedRef(&'a [String]),
    Format1Links,
    UntypedLink,
}

fn classify_link_field<'a>(
    schema: &'a fes2_model::KbSchema,
    tspec: Option<&'a TypeSpec>,
    field: &str,
) -> LinkFieldKind<'a> {
    if UNIVERSAL_REQUIRED_FIELDS.contains(&field) || UNIVERSAL_OPTIONAL_FIELDS.contains(&field) {
        return LinkFieldKind::NotLink;
    }
    if let Some(fspec) = tspec.and_then(|ts| ts.fields.get(field)) {
        return match fspec.field_type {
            FieldType::Ref | FieldType::RefList => {
                LinkFieldKind::TypedRef(fspec.target_types.as_slice())
            }
            FieldType::List => match fspec.items.as_deref() {
                Some(it) if matches!(it.item_type, FieldType::Ref | FieldType::RefList) => {
                    LinkFieldKind::TypedRef(it.target_types.as_slice())
                }
                Some(_) | None => {
                    if field == "links" {
                        LinkFieldKind::Format1Links
                    } else {
                        LinkFieldKind::NotLink
                    }
                }
            },
            FieldType::Text
            | FieldType::Number
            | FieldType::Boolean
            | FieldType::Date
            | FieldType::Timestamp
            | FieldType::Select
            | FieldType::Sequence
            | FieldType::Object
            | FieldType::Any => LinkFieldKind::NotLink,
        };
    }
    if field == "links" {
        return LinkFieldKind::Format1Links;
    }
    if schema.relations.contains_key(field) || tspec.is_none() || schema.is_schemaless {
        return LinkFieldKind::UntypedLink;
    }
    if !schema.is_strict_fields(None) {
        return LinkFieldKind::UntypedLink;
    }
    LinkFieldKind::NotLink
}

fn extract_link_refs_from_value(val: &serde_json::Value, allow_link_objects: bool) -> Vec<String> {
    match val {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Object(obj) if allow_link_objects => {
            extract_ref_from_link_object(obj).into_iter().collect()
        }
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(|item| match item {
                serde_json::Value::String(s) => Some(s.clone()),
                serde_json::Value::Object(obj) if allow_link_objects => {
                    extract_ref_from_link_object(obj)
                }
                serde_json::Value::Null
                | serde_json::Value::Bool(_)
                | serde_json::Value::Number(_)
                | serde_json::Value::Array(_)
                | serde_json::Value::Object(_) => None,
            })
            .collect(),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Object(_) => Vec::new(),
    }
}

fn extract_ref_from_link_object(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    let raw_target = obj.get("target")?.as_str()?.trim();
    if raw_target.is_empty() {
        return None;
    }
    let explicit_kb = obj
        .get("kb")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match explicit_kb {
        Some(kb) if !raw_target.contains(':') => Some(format!("{kb}:{raw_target}")),
        Some(_) | None => Some(raw_target.to_owned()),
    }
}

/// Validates target existence and `target_types` compatibility for reference/link fields in a patch.
pub(crate) fn validate_link_targets_for_patch(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    index: &SqliteIndex,
    entry_type: &str,
    ops: &[PatchOp],
) -> Result<(), FesError> {
    let scope = scoped.read_scope();
    let schema = handle.schema();
    let tspec = schema.get_type_spec(entry_type);
    let mut violations = Vec::new();
    let lint_ctx = LintValidationContext {
        scoped,
        handle,
        index,
        scope: &scope,
        permissive: false,
    };

    for op in ops {
        let (field, val) = match op {
            PatchOp::Append { field, value } | PatchOp::Set { field, value } => (field, value),
            PatchOp::Remove { .. }
            | PatchOp::Unset { .. }
            | PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => continue,
        };
        let (target_types, allow_link_objects): (&[String], bool) =
            match classify_link_field(schema, tspec, field) {
                LinkFieldKind::NotLink => continue,
                LinkFieldKind::TypedRef(types) => (types, false),
                LinkFieldKind::Format1Links => (&[], true),
                LinkFieldKind::UntypedLink => (&[], false),
            };
        let refs = extract_link_refs_from_value(val, allow_link_objects);

        for raw_ref in refs {
            let trimmed = raw_ref.trim();
            let (dst_kb_opt, raw_id) = split_entry_ref(trimmed);
            let target_kb = dst_kb_opt.unwrap_or(handle.name());
            if !scope.contains(target_kb) {
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!("link target KB '{target_kb}' not found in active library"),
                )
                .with_suggestion(
                    "Check the target KB prefix or pass --force to allow a forward link.",
                ));
            }
            if index.resolve_link_target(target_kb, raw_id)?.is_none() {
                let suggestion = build_missing_link_suggestion(
                    handle.name(),
                    dst_kb_opt.is_none(),
                    target_kb,
                    raw_id,
                    index,
                    &scope,
                )?;
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("link target '{target_kb}:{raw_id}' does not exist"),
                )
                .with_suggestion(suggestion));
            }
            if !target_types.is_empty() {
                check_ref_values_against_targets(
                    &lint_ctx,
                    field,
                    target_types,
                    &serde_json::Value::String(trimmed.to_owned()),
                    &mut violations,
                )?;
            }
        }
    }

    if !violations.is_empty() {
        return Err(
            build_validation_error(entry_type, violations).with_suggestion(
                "Link to an entry of an allowed target type or pass --force to override.",
            ),
        );
    }
    Ok(())
}

fn build_missing_link_suggestion(
    source_kb: &str,
    is_bare: bool,
    target_kb: &str,
    raw_id: &str,
    index: &SqliteIndex,
    scope: &fes2_model::ReadScope,
) -> Result<String, FesError> {
    if is_bare {
        let matches = index.resolve_link_target_across_scope(source_kb, raw_id, scope)?;
        match matches.as_slice() {
            [EntryKey {
                kb: other_kb,
                id: resolved_id,
            }] => {
                return Ok(format!(
                    "Qualify as '{other_kb}:{resolved_id}', create '{target_kb}:{raw_id}' first, or pass --force to allow a forward link."
                ));
            }
            many if many.len() > 1 => {
                let cands: Vec<&str> = many.iter().map(|EntryKey { kb, .. }| kb.as_str()).collect();
                return Ok(format!(
                    "Disambiguate as '<kb>:{raw_id}' across [{}], or pass --force to allow a forward link.",
                    cands.join(", ")
                ));
            }
            _ => {}
        }
    }
    Ok(format!(
        "Create '{target_kb}:{raw_id}' first or pass --force to allow a forward link."
    ))
}

pub(crate) fn expand_template(
    tmpl: &str,
    slug: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> String {
    let mut out = String::with_capacity(tmpl.len());
    let mut rest = tmpl;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let key = &after_open[..close];
        if key == "slug" {
            out.push_str(slug);
        } else if let Some(s) = fields.get(key).and_then(serde_json::Value::as_str) {
            out.push_str(s);
        } else {
            out.push('{');
            out.push_str(key);
            out.push('}');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn expand_path_template(
    tmpl: &str,
    slug: &str,
    entry_id: &str,
    fields: &BTreeMap<String, serde_json::Value>,
) -> Result<String, FesError> {
    let mut out = String::with_capacity(tmpl.len());
    let mut rest = tmpl;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            out.push_str(&rest[open..]);
            return Ok(out);
        };
        let key = &after_open[..close];
        if key == "slug" {
            out.push_str(slug);
        } else if key == "id" {
            out.push_str(entry_id);
        } else if let Some(s) = fields.get(key).and_then(serde_json::Value::as_str) {
            validate_path_template_value(key, s)?;
            out.push_str(s);
        } else {
            out.push('{');
            out.push_str(key);
            out.push('}');
        }
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn validate_path_template_value(field: &str, val: &str) -> Result<(), FesError> {
    let trimmed = val.trim();
    let has_drive = trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':';
    if trimmed.is_empty()
        || trimmed == "."
        || val.contains("..")
        || val.contains('/')
        || val.contains('\\')
        || val.contains('\0')
        || has_drive
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "field '{field}' value '{val}' contains forbidden path traversal or separator characters for default_path"
            ),
        ));
    }
    Ok(())
}
