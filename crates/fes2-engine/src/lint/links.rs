//! Link findings for `fes lint`.
//!
//! A broken link is classified as missing, or as an unqualified id that matches an entry in one
//! or several other KBs. Embedded asset paths are checked to exist inside the KB root.

use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{
    split_entry_ref, BrokenLinkClassification, EntryKey, LintFinding, LintSeverity, ReadScope,
};
use fes2_patch::ParsedEntry;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const MAX_BARE_LINK_DEPTH: usize = 32;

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
        [EntryKey {
            kb: target_kb,
            id: resolved_id,
        }] => {
            let hint = if rel == "wikilink" {
                format!(
                    "qualify as [[{target_kb}:{resolved_id}]] (or run `scripts/fes2-legacy-tools.py qualify-cross-kb-links . --dry-run` from a FeS2 source checkout)"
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
            let cands: Vec<String> = many.iter().map(|EntryKey { kb, .. }| kb.clone()).collect();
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
    let links_bare = || {
        parsed
            .fields
            .get("links")
            .and_then(Value::as_array)
            .is_some_and(|arr| links_array_contains_bare_ref(arr, rel, dst_id))
    };
    if let Some(val) = parsed.fields.get(rel) {
        return value_contains_bare_ref(val, dst_id, 0) || links_bare();
    }
    if rel.contains('.') {
        if let Some(is_bare) = dotted_field_contains_bare_ref(&parsed.fields, rel, dst_id) {
            return is_bare || links_bare();
        }
    }
    if links_bare() {
        return true;
    }
    parsed.fields.iter().any(|(key, val)| {
        !matches!(
            key.as_str(),
            "id" | "title" | "type" | "summary" | "tags" | "aliases" | "links"
        ) && value_contains_bare_ref(val, dst_id, 0)
    })
}

fn dotted_field_contains_bare_ref(
    fields: &BTreeMap<String, Value>,
    rel: &str,
    dst_id: &str,
) -> Option<bool> {
    let segments: Vec<&str> = rel.split('.').collect();
    if segments.len() < 2 {
        return fields
            .get(rel)
            .map(|val| value_contains_bare_ref(val, dst_id, 0));
    }
    let mut matched_root = false;
    for prefix_len in (1..segments.len()).rev() {
        let root_val = if prefix_len == 1 {
            fields.get(segments[0])
        } else {
            let compound = segments[..prefix_len].join(".");
            fields.get(compound.as_str())
        };
        if let Some(val) = root_val {
            matched_root = true;
            if nested_path_contains_bare_ref(val, &segments[prefix_len..], dst_id, 0) {
                return Some(true);
            }
        }
    }
    matched_root.then_some(false)
}

fn nested_path_contains_bare_ref(
    val: &Value,
    segments: &[&str],
    dst_id: &str,
    depth: usize,
) -> bool {
    if depth > MAX_BARE_LINK_DEPTH {
        return false;
    }
    if segments.is_empty() {
        return value_contains_bare_ref(val, dst_id, 0);
    }
    match val {
        Value::Array(arr) => arr
            .iter()
            .any(|item| nested_path_contains_bare_ref(item, segments, dst_id, depth + 1)),
        Value::Object(map) => {
            for split_len in 1..=segments.len() {
                let child = if split_len == 1 {
                    map.get(segments[0])
                } else {
                    let compound = segments[..split_len].join(".");
                    map.get(compound.as_str())
                };
                if let Some(next) = child {
                    if nested_path_contains_bare_ref(
                        next,
                        &segments[split_len..],
                        dst_id,
                        depth + 1,
                    ) {
                        return true;
                    }
                }
            }
            false
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => false,
    }
}

fn links_array_contains_bare_ref(items: &[Value], rel: &str, dst_id: &str) -> bool {
    let clean_dst = dst_id.strip_suffix(".md").unwrap_or(dst_id);
    items.iter().any(|item| {
        let Some(obj) = item.as_object() else {
            return false;
        };
        let has_explicit_kb = obj
            .get("kb")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if has_explicit_kb {
            return false;
        }
        let item_rel = obj
            .get("relation")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("related");
        if item_rel != rel {
            return false;
        }
        obj.get("target")
            .and_then(Value::as_str)
            .is_some_and(|raw| {
                let (opt_kb, bare_id) = split_entry_ref(raw.trim());
                opt_kb.is_none()
                    && bare_id.strip_suffix(".md").unwrap_or(bare_id).trim() == clean_dst
            })
    })
}

fn value_contains_bare_ref(val: &Value, dst_id: &str, depth: usize) -> bool {
    if depth > MAX_BARE_LINK_DEPTH {
        return false;
    }
    let clean_dst = dst_id.strip_suffix(".md").unwrap_or(dst_id);
    match val {
        Value::String(s) => {
            let (opt_kb, bare_id) = split_entry_ref(s);
            opt_kb.is_none() && bare_id.strip_suffix(".md").unwrap_or(bare_id) == clean_dst
        }
        Value::Array(arr) => arr
            .iter()
            .any(|item| value_contains_bare_ref(item, dst_id, depth + 1)),
        Value::Object(obj) => obj
            .values()
            .any(|v| value_contains_bare_ref(v, dst_id, depth + 1)),
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

enum AssetResolveStatus {
    Found,
    Missing,
    OutsideRoot(String),
}

pub(crate) fn lint_asset_embeds(
    handle: &KbHandle,
    parsed: &ParsedEntry,
    (id, rel_path): (&str, &str),
    findings: &mut Vec<LintFinding>,
) {
    if parsed.asset_embeds.is_empty() {
        return;
    }
    let Ok(canon_root) = std::fs::canonicalize(handle.root_dir()) else {
        return;
    };
    let entry_parent = Path::new(rel_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty());
    let mut seen = BTreeSet::new();

    for embed in &parsed.asset_embeds {
        if !seen.insert(embed.raw_path.as_str()) {
            continue;
        }
        match check_asset_embed_path(
            handle.root_dir(),
            &canon_root,
            entry_parent,
            &embed.raw_path,
        ) {
            AssetResolveStatus::Found => {}
            AssetResolveStatus::OutsideRoot(reason) => {
                findings.push(LintFinding::new(
                    handle.name(),
                    Some(id.to_owned()),
                    rel_path,
                    LintSeverity::Error,
                    "outside_kb_root",
                    format!(
                        "embedded asset '{}' on line {} {reason}",
                        embed.raw_path, embed.line
                    ),
                ));
            }
            AssetResolveStatus::Missing => {
                findings.push(LintFinding::new(
                    handle.name(),
                    Some(id.to_owned()),
                    rel_path,
                    LintSeverity::Warning,
                    "missing_asset",
                    format!(
                        "embedded asset '{}' on line {} not found inside KB root",
                        embed.raw_path, embed.line
                    ),
                ));
            }
        }
    }
}

fn sanitize_relative_asset_path(raw: &str) -> Result<PathBuf, &'static str> {
    let has_drive =
        raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':';
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || has_drive {
        return Err("is not a safe relative path inside the KB root");
    }
    let stripped = raw.strip_prefix("./").unwrap_or(raw);
    let path = Path::new(stripped);
    if path.is_absolute() || stripped.starts_with('/') {
        return Err("must be a relative path inside the KB root");
    }
    let mut clean = PathBuf::new();
    for seg in stripped.split('/') {
        if seg.is_empty() || seg == "." {
            return Err("contains invalid empty or '.' path segments");
        }
        if seg == ".." {
            return Err("escapes KB root via '..' path traversal");
        }
    }
    for comp in path.components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_)
            | Component::CurDir => {
                return Err("escapes KB root");
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("is empty");
    }
    Ok(clean)
}

fn check_single_candidate(kb_root: &Path, canon_root: &Path, rel: &Path) -> AssetResolveStatus {
    let mut cur = kb_root.to_path_buf();
    let mut final_is_file = false;
    for comp in rel.components() {
        cur.push(comp);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return AssetResolveStatus::OutsideRoot(
                        "resolves through a symlink (symlinks are forbidden for embedded assets)"
                            .to_owned(),
                    );
                }
                final_is_file = meta.is_file();
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return AssetResolveStatus::Missing;
            }
            Err(_) => {
                return AssetResolveStatus::Missing;
            }
        }
    }
    let Ok(canon_target) = std::fs::canonicalize(&cur) else {
        return AssetResolveStatus::OutsideRoot("failed canonical containment check".to_owned());
    };
    if !canon_target.starts_with(canon_root) {
        return AssetResolveStatus::OutsideRoot("resolves outside KB root".to_owned());
    }
    if final_is_file {
        AssetResolveStatus::Found
    } else {
        AssetResolveStatus::Missing
    }
}

fn check_asset_embed_path(
    kb_root: &Path,
    canon_root: &Path,
    entry_parent: Option<&Path>,
    raw_path: &str,
) -> AssetResolveStatus {
    let clean_rel = match sanitize_relative_asset_path(raw_path) {
        Ok(p) => p,
        Err(reason) => return AssetResolveStatus::OutsideRoot(reason.to_owned()),
    };
    match check_single_candidate(kb_root, canon_root, &clean_rel) {
        AssetResolveStatus::Found => return AssetResolveStatus::Found,
        AssetResolveStatus::OutsideRoot(reason) => return AssetResolveStatus::OutsideRoot(reason),
        AssetResolveStatus::Missing => {}
    }
    if let Some(parent) = entry_parent {
        let sibling_rel = parent.join(&clean_rel);
        return check_single_candidate(kb_root, canon_root, &sibling_rel);
    }
    AssetResolveStatus::Missing
}

#[cfg(test)]
mod tests {
    use super::{is_bare_link, MAX_BARE_LINK_DEPTH};
    use fes2_patch::parse_entry_lenient;

    #[test]
    fn is_bare_link_short_circuits_top_level_and_handles_compound_and_depth_32_refs() {
        let md = concat!(
            "---\n",
            "id: p1\n",
            "title: P1\n",
            "type: pitch\n",
            "notes: doc-1\n",
            "depends_on: [\"alpha:doc-1\"]\n",
            "\"meta.v1\":\n",
            "  \"ref.bare\": doc-1\n",
            "  \"ref.qual\": \"alpha:doc-1\"\n",
            "---\n\nBody.\n"
        );
        let parsed = parse_entry_lenient(md, "p1").unwrap_or_else(|e| panic!("{}", e.message));
        assert!(!is_bare_link(
            "alpha",
            &parsed,
            "depends_on",
            "alpha",
            "doc-1"
        ));
        assert!(is_bare_link(
            "alpha",
            &parsed,
            "meta.v1.ref.bare",
            "alpha",
            "doc-1"
        ));
        assert!(!is_bare_link(
            "alpha",
            &parsed,
            "meta.v1.ref.qual",
            "alpha",
            "doc-1"
        ));

        let mut deep_md = String::from("---\nid: d1\ntitle: D1\ntype: node\n");
        let mut path_parts = Vec::with_capacity(MAX_BARE_LINK_DEPTH);
        for level in 0..MAX_BARE_LINK_DEPTH {
            let pad = "  ".repeat(level);
            deep_md.push_str(&format!("{pad}n{level}:\n"));
            path_parts.push(format!("n{level}"));
        }
        let leaf_pad = "  ".repeat(MAX_BARE_LINK_DEPTH);
        deep_md.push_str(&format!("{leaf_pad}refs: [doc-1]\n---\n\nDeep.\n"));
        path_parts.push("refs".to_owned());
        let deep_rel = path_parts.join(".");
        let deep_parsed =
            parse_entry_lenient(&deep_md, "d1").unwrap_or_else(|e| panic!("{}", e.message));
        assert!(is_bare_link(
            "alpha",
            &deep_parsed,
            &deep_rel,
            "alpha",
            "doc-1"
        ));
    }
}
