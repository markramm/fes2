//! Format-1 & schema compatibility lint checks: `meta_format_version`, unknown field types,
//! unknown `kb.yaml` keys, opt-in strict vs permissive undeclared fields/types, and `links:` shape.

use crate::library::KbHandle;
use crate::validate::{
    is_format1_links_field, validate_entry_fields_for_lint, LintValidationContext,
};
use fes2_model::{LintFinding, LintSeverity, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS};
use fes2_patch::ParsedEntry;

/// Emits KB-level format compatibility warnings (unsupported `meta_format_version`,
/// degraded unknown Format-1 field types, and at most one warning for unrecognized top-level keys).
pub(crate) fn lint_kb_schema_compat(handle: &KbHandle, findings: &mut Vec<LintFinding>) {
    let schema = handle.schema();
    if let Some(msg) = schema.unsupported_meta_format_warning(handle.name()) {
        findings.push(LintFinding::new(
            handle.name(),
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "unsupported_meta_format",
            msg,
        ));
    }
    for u in &schema.unknown_field_types {
        findings.push(LintFinding::new(
            handle.name(),
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "unknown_field_type",
            format!(
                "type '{}' field '{}' uses unknown field type '{}'; treated as text",
                u.type_name, u.field_path, u.raw_type
            ),
        ));
    }
    let unknown_keys = schema.unknown_top_level_keys();
    if !unknown_keys.is_empty() {
        findings.push(LintFinding::new(
            handle.name(),
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "unknown_schema_key",
            format!(
                "unrecognized top-level kb.yaml key(s) preserved untouched: {}",
                unknown_keys.join(", ")
            ),
        ));
    }
}

/// Validates a single entry's fields and Format-1 `links:` list for `fes lint`.
pub(crate) fn lint_entry_schema_and_links(
    vctx: &LintValidationContext<'_>,
    id: &str,
    etype: &str,
    rel_path: &str,
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) {
    let handle = vctx.handle;
    let schema = handle.schema();

    if let Some(tspec) = schema.types.get(etype) {
        if let Err(err) = validate_entry_fields_for_lint(vctx, etype, &parsed.fields) {
            findings.push(LintFinding::new(
                handle.name(),
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Error,
                "schema_validation",
                err.message,
            ));
        }
        let strict = schema.is_strict_fields(Some(etype));
        if !vctx.permissive && !strict {
            for (key, val) in &parsed.fields {
                let is_universal = UNIVERSAL_REQUIRED_FIELDS.contains(&key.as_str())
                    || UNIVERSAL_OPTIONAL_FIELDS.contains(&key.as_str());
                if !is_universal
                    && !tspec.fields.contains_key(key)
                    && !is_format1_links_field(schema, key, val)
                {
                    findings.push(LintFinding::new(
                        handle.name(),
                        Some(id.to_owned()),
                        rel_path,
                        LintSeverity::Warning,
                        "schema_validation",
                        format!("undeclared field '{key}' on type '{etype}'"),
                    ));
                }
            }
        }
        if !tspec.fields.contains_key("links") {
            lint_format1_links_shape(handle.name(), id, rel_path, parsed, findings);
        }
    } else {
        if !schema.is_schemaless && !(schema.is_format1() && schema.types.is_empty()) {
            let severity = if schema.is_format1() && !schema.is_strict_fields(None) {
                LintSeverity::Warning
            } else {
                LintSeverity::Error
            };
            findings.push(LintFinding::new(
                handle.name(),
                Some(id.to_owned()),
                rel_path,
                severity,
                "schema_validation",
                format!("unknown entry type '{etype}' in KB '{}'", handle.name()),
            ));
        }
        lint_format1_links_shape(handle.name(), id, rel_path, parsed, findings);
    }
}

fn lint_format1_links_shape(
    kb_name: &str,
    id: &str,
    rel_path: &str,
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) {
    let Some(items) = parsed
        .fields
        .get("links")
        .and_then(serde_json::Value::as_array)
    else {
        return;
    };
    for (idx, item) in items.iter().enumerate() {
        let valid_target = item
            .as_object()
            .and_then(|obj| obj.get("target"))
            .and_then(serde_json::Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !valid_target {
            findings.push(LintFinding::new(
                kb_name,
                Some(id.to_owned()),
                rel_path,
                LintSeverity::Warning,
                "schema_validation",
                format!("links[{idx}] is missing a non-empty string 'target'"),
            ));
        }
    }
}
