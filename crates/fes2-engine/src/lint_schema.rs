//! Format-1 & schema compatibility lint checks: `meta_format_version`, unknown field types,
//! unknown `kb.yaml` keys, opt-in strict vs permissive undeclared fields/types, and `links:` shape.

use crate::library::KbHandle;
use crate::validate::{
    is_format1_links_field, validate_entry_fields_for_lint, LintValidationContext,
};
use fes2_model::{
    split_entry_ref, LintFinding, LintSeverity, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
};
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
    for r in &schema.refused_meta_fields {
        findings.push(LintFinding::new(
            handle.name(),
            None,
            "kb.yaml",
            LintSeverity::Warning,
            "refused_meta_fields",
            format!(
                "refused meta_fields declaration '{}' in {}: {} (ignored for reads)",
                r.declaration, r.scope, r.reason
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

    if let Some(tspec) = schema.get_type_spec(etype) {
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
                let is_links_key = schema.is_format1() && key == "links";
                if !is_universal
                    && !tspec.fields.contains_key(key)
                    && !is_format1_links_field(schema, key, val)
                    && !is_links_key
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
        if !vctx.permissive
            && !schema.is_schemaless
            && !(schema.is_format1() && schema.types.is_empty())
        {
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

fn push_links_warning(
    findings: &mut Vec<LintFinding>,
    kb_name: &str,
    id: &str,
    rel_path: &str,
    message: String,
) {
    findings.push(LintFinding::new(
        kb_name,
        Some(id.to_owned()),
        rel_path,
        LintSeverity::Warning,
        "schema_validation",
        message,
    ));
}

fn lint_format1_links_shape(
    kb_name: &str,
    id: &str,
    rel_path: &str,
    parsed: &ParsedEntry,
    findings: &mut Vec<LintFinding>,
) {
    let Some(links_val) = parsed.fields.get("links") else {
        return;
    };
    if links_val.is_null() {
        return;
    }
    let Some(items) = links_val.as_array() else {
        push_links_warning(
            findings,
            kb_name,
            id,
            rel_path,
            "links must be a list of link objects".to_owned(),
        );
        return;
    };
    for (idx, item) in items.iter().enumerate() {
        lint_single_format1_link(kb_name, id, rel_path, idx, item, findings);
    }
}

fn lint_single_format1_link(
    kb_name: &str,
    id: &str,
    rel_path: &str,
    idx: usize,
    item: &serde_json::Value,
    findings: &mut Vec<LintFinding>,
) {
    let Some(obj) = item.as_object() else {
        push_links_warning(
            findings,
            kb_name,
            id,
            rel_path,
            format!("links[{idx}] is missing a non-empty string 'target'"),
        );
        return;
    };
    if let Some(rel_val) = obj.get("relation") {
        if !rel_val.is_null() && !rel_val.is_string() {
            push_links_warning(
                findings,
                kb_name,
                id,
                rel_path,
                format!("links[{idx}] 'relation' must be a string"),
            );
        }
    }
    let mut explicit_kb: Option<&str> = None;
    if let Some(kb_val) = obj.get("kb") {
        if !kb_val.is_null() {
            match kb_val.as_str().map(str::trim) {
                Some(s) if !s.is_empty() => explicit_kb = Some(s),
                Some(_) => {}
                None => push_links_warning(
                    findings,
                    kb_name,
                    id,
                    rel_path,
                    format!("links[{idx}] 'kb' must be a string"),
                ),
            }
        }
    }
    let target_raw = obj
        .get("target")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(target_raw) = target_raw else {
        push_links_warning(
            findings,
            kb_name,
            id,
            rel_path,
            format!("links[{idx}] is missing a non-empty string 'target'"),
        );
        return;
    };
    let (target_kb_opt, raw_id) = split_entry_ref(target_raw);
    let dst_id = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
    if dst_id.is_empty() {
        push_links_warning(
            findings,
            kb_name,
            id,
            rel_path,
            format!("links[{idx}] 'target' resolves to an empty entry id"),
        );
    }
    if let (Some(exp_kb), Some(pref_kb)) = (explicit_kb, target_kb_opt) {
        if exp_kb != pref_kb {
            push_links_warning(
                findings,
                kb_name,
                id,
                rel_path,
                format!(
                    "links[{idx}] explicit kb '{exp_kb}' conflicts with target prefix '{pref_kb}:'"
                ),
            );
        }
    }
}
