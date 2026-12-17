use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{split_entry_ref, BrokenLinkClassification, LintFinding, LintSeverity, ReadScope};
use fes2_patch::ParsedEntry;
use serde_json::Value;

pub(crate) fn classify_broken_link(
    handle: &KbHandle,
    index: &SqliteIndex,
    scope: &ReadScope,
    parsed: &ParsedEntry,
    (id, rel_path, rel, dst_kb, dst_id): (&str, &str, &str, &str, &str),
) -> LintFinding {
    let mut finding = LintFinding::new(
        handle.name(),
        Some(id.to_owned()),
        rel_path,
        LintSeverity::Error,
        "broken_link",
        format!("unresolved {rel} target '{dst_kb}:{dst_id}'"),
    );

    if !is_bare_link(handle.name(), parsed, rel, dst_kb, dst_id) {
        finding.classification = Some(BrokenLinkClassification::Missing);
        return finding;
    }

    let matches = index.resolve_link_target_across_scope(handle.name(), dst_id, scope);
    match matches.as_slice() {
        [] => {
            finding.classification = Some(BrokenLinkClassification::Missing);
        }
        [(target_kb, resolved_id)] => {
            let hint = if rel == "wikilink" {
                format!(
                    "qualify as [[{target_kb}:{resolved_id}]] or run `fes migrate . --qualify-cross-kb-links --dry-run`"
                )
            } else {
                format!("qualify {rel} reference as '{target_kb}:{resolved_id}'")
            };
            finding.message = format!(
                "unresolved {rel} target '{dst_kb}:{dst_id}' (unqualified cross-KB target matches '{target_kb}:{resolved_id}')"
            );
            finding.classification = Some(BrokenLinkClassification::UnqualifiedCrossKb);
            finding.target_kb = Some(target_kb.clone());
            finding.candidate_kbs = vec![target_kb.clone()];
            finding.hint = Some(hint);
        }
        many => {
            let cands: Vec<String> = many.iter().map(|(kb, _)| kb.clone()).collect();
            let hint = format!(
                "disambiguate target across candidate KBs [{}] using '<kb>:{dst_id}'",
                cands.join(", ")
            );
            finding.message = format!(
                "unresolved {rel} target '{dst_kb}:{dst_id}' (ambiguous cross-KB target matches: {})",
                cands.join(", ")
            );
            finding.classification = Some(BrokenLinkClassification::AmbiguousCrossKb);
            finding.candidate_kbs = cands;
            finding.hint = Some(hint);
        }
    }
    finding
}

fn is_bare_link(
    source_kb: &str,
    parsed: &ParsedEntry,
    rel: &str,
    dst_kb: &str,
    dst_id: &str,
) -> bool {
    if dst_kb != source_kb {
        return false;
    }
    if rel == "wikilink" {
        return parsed.wikilinks.iter().any(|wl| {
            wl.kb.is_none() && wl.target_id.strip_suffix(".md").unwrap_or(&wl.target_id) == dst_id
        });
    }
    if let Some(val) = parsed.fields.get(rel) {
        return value_contains_bare_ref(val, dst_id);
    }
    parsed.fields.iter().any(|(key, val)| {
        !matches!(
            key.as_str(),
            "id" | "title" | "type" | "summary" | "tags" | "aliases"
        ) && value_contains_bare_ref(val, dst_id)
    })
}

fn value_contains_bare_ref(val: &Value, dst_id: &str) -> bool {
    let clean_dst = dst_id.strip_suffix(".md").unwrap_or(dst_id);
    match val {
        Value::String(s) => {
            let (opt_kb, bare_id) = split_entry_ref(s);
            opt_kb.is_none() && bare_id.strip_suffix(".md").unwrap_or(bare_id) == clean_dst
        }
        Value::Array(arr) => arr.iter().any(|item| value_contains_bare_ref(item, dst_id)),
        Value::Object(obj) => obj.values().any(|v| value_contains_bare_ref(v, dst_id)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}
