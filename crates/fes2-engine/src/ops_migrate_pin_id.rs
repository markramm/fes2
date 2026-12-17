//! ID allocation strategies for `fes migrate --pin-ids` (`stem`, `path`, `title-slug`).

use crate::ops_migrate_transform::{extract_first_h1, value_as_trimmed_string};
use crate::ops_migrate_yaml::{parse_yaml_frontmatter, split_frontmatter_bytes};
use fes2_model::id::MAX_ENTRY_ID_LEN;
use fes2_model::{EntryId, PinIdStrategy};
use std::collections::BTreeSet;
use std::path::Path;

/// Allocates a unique pinned ID for an id-less Markdown file according to `strategy`.
pub(crate) fn allocate_pin_id(
    rel_path: &Path,
    raw: &[u8],
    strategy: PinIdStrategy,
    used_ids_lower: &mut BTreeSet<String>,
) -> String {
    let stem = rel_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("entry");
    match strategy {
        PinIdStrategy::Stem => allocate_stem_first(rel_path, stem, used_ids_lower),
        PinIdStrategy::Path => allocate_path_first(rel_path, used_ids_lower),
        PinIdStrategy::TitleSlug => allocate_title_slug_first(rel_path, raw, stem, used_ids_lower),
    }
}

fn allocate_stem_first(
    rel_path: &Path,
    stem: &str,
    used_ids_lower: &mut BTreeSet<String>,
) -> String {
    let stem_candidate = normalize_candidate_id(stem);
    if insert_unique_lower(used_ids_lower, &stem_candidate) {
        return stem_candidate;
    }
    let rel_candidate = rel_path_candidate_id(rel_path, stem);
    if insert_unique_lower(used_ids_lower, &rel_candidate) {
        return rel_candidate;
    }
    allocate_numbered(&rel_candidate, used_ids_lower)
}

fn allocate_path_first(rel_path: &Path, used_ids_lower: &mut BTreeSet<String>) -> String {
    let rel_str = rel_path.to_string_lossy().replace('\\', "/");
    let path_candidate = EntryId::from_rel_path(&rel_str);
    if insert_unique_lower(used_ids_lower, &path_candidate) {
        return path_candidate;
    }
    allocate_numbered(&path_candidate, used_ids_lower)
}

fn allocate_title_slug_first(
    rel_path: &Path,
    raw: &[u8],
    stem: &str,
    used_ids_lower: &mut BTreeSet<String>,
) -> String {
    let base = extract_title_for_slug(rel_path, raw)
        .map(|title| EntryId::slugify(&title))
        .unwrap_or_else(|| EntryId::slugify(stem));
    if insert_unique_lower(used_ids_lower, &base) {
        return base;
    }
    allocate_numbered(&base, used_ids_lower)
}

fn extract_title_for_slug(rel_path: &Path, raw: &[u8]) -> Option<String> {
    let (fm_inner, _, _, fm_bytes) = split_frontmatter_bytes(raw);
    if fm_bytes > 0 {
        if let Ok(fm_str) = std::str::from_utf8(fm_inner) {
            if let Ok(fm_map) = parse_yaml_frontmatter(fm_str, rel_path) {
                if let Some(title) = fm_map
                    .get("title")
                    .and_then(value_as_trimmed_string)
                    .filter(|s| !s.is_empty())
                {
                    return Some(title);
                }
            }
        }
    }
    let text = std::str::from_utf8(raw).ok()?;
    let after_bom = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let body = if fm_bytes > 0 && fm_bytes <= raw.len() {
        std::str::from_utf8(&raw[fm_bytes..]).unwrap_or(after_bom)
    } else {
        after_bom
    };
    extract_first_h1(body)
}

fn insert_unique_lower(used_ids_lower: &mut BTreeSet<String>, candidate: &str) -> bool {
    let lower = candidate.to_ascii_lowercase();
    if used_ids_lower.contains(&lower) {
        false
    } else {
        used_ids_lower.insert(lower);
        true
    }
}

fn allocate_numbered(base: &str, used_ids_lower: &mut BTreeSet<String>) -> String {
    let mut suffix = 2usize;
    loop {
        let numbered = append_numeric_suffix(base, suffix);
        if insert_unique_lower(used_ids_lower, &numbered) {
            return numbered;
        }
        suffix += 1;
    }
}

fn normalize_candidate_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() <= MAX_ENTRY_ID_LEN && EntryId::parse_lenient(trimmed).is_ok() {
        trimmed.to_owned()
    } else {
        EntryId::slugify(raw)
    }
}

fn rel_path_candidate_id(rel_path: &Path, fallback_stem: &str) -> String {
    let without_ext = rel_path.with_extension("");
    let segments: Vec<String> = without_ext
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .filter(|s| !s.is_empty())
        .map(normalize_candidate_id)
        .collect();
    if segments.is_empty() {
        return normalize_candidate_id(fallback_stem);
    }
    let joined = segments.join("/");
    if joined.len() <= MAX_ENTRY_ID_LEN && EntryId::parse_lenient(&joined).is_ok() {
        joined
    } else {
        EntryId::slugify(&without_ext.to_string_lossy())
    }
}

fn append_numeric_suffix(base: &str, suffix: usize) -> String {
    let tag = format!("-{suffix}");
    let max_base_len = MAX_ENTRY_ID_LEN.saturating_sub(tag.len());
    let mut prefix: String = base.chars().take(max_base_len).collect();
    while prefix.ends_with('/') {
        prefix.pop();
    }
    if prefix.is_empty() {
        format!("entry{tag}")
    } else {
        format!("{prefix}{tag}")
    }
}
