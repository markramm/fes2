use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{split_entry_ref, BrokenLinkClassification, LintFinding, LintSeverity, ReadScope};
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
        if value_contains_bare_ref(val, dst_id, 0) {
            return true;
        }
    }
    if rel.contains('.') {
        if let Some(is_bare) = dotted_field_contains_bare_ref(&parsed.fields, rel, dst_id) {
            if is_bare {
                return true;
            }
            return parsed
                .fields
                .get("links")
                .and_then(Value::as_array)
                .is_some_and(|arr| links_array_contains_bare_ref(arr, rel, dst_id));
        }
    }
    if let Some(links_arr) = parsed.fields.get("links").and_then(Value::as_array) {
        if links_array_contains_bare_ref(links_arr, rel, dst_id) {
            return true;
        }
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
    let mut parts = rel.split('.');
    let root = parts.next()?;
    let root_val = fields.get(root)?;
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        return Some(value_contains_bare_ref(root_val, dst_id, 0));
    }
    Some(nested_path_contains_bare_ref(root_val, &rest, dst_id, 0))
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
    let Some((head, tail)) = segments.split_first() else {
        return value_contains_bare_ref(val, dst_id, depth);
    };
    match val {
        Value::Array(arr) => arr
            .iter()
            .any(|item| nested_path_contains_bare_ref(item, segments, dst_id, depth + 1)),
        Value::Object(map) => map
            .get(*head)
            .is_some_and(|child| nested_path_contains_bare_ref(child, tail, dst_id, depth + 1)),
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
