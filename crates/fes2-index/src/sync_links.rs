//! Native Format-1 `links: [{target, relation, kb?, note?}]` frontmatter graph edge indexing.

use crate::fs_scan::{collect_meta_files, DiskFileStat};
use crate::sync::{KbDiskSource, KbSyncStats};
use crate::sync_entry::{epistemic_role_str, sql_err};
use fes2_model::{default_epistemic_role, split_entry_ref, EntryId, FesError, KbSchema};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient, ParsedEntry};
use rusqlite::{params, Transaction};
use std::collections::BTreeSet;

/// Reads and parses a single markdown file for indexing, returning `(raw_hash, parsed, eid)` or
/// `Ok(None)` when skipped due to non-UTF-8 / corrupt frontmatter / invalid ID (appending a warning).
pub(crate) fn read_and_parse_md_for_sync(
    kb_name: &str,
    f: &DiskFileStat,
    warnings: &mut Vec<String>,
) -> Result<Option<(String, ParsedEntry, EntryId)>, FesError> {
    let raw = match std::fs::read_to_string(&f.abs_path) {
        Ok(raw) => raw,
        Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
            warnings.push(format!(
                "{kb_name}:{}: skipped non-UTF-8 markdown file: {err}",
                f.rel_path
            ));
            return Ok(None);
        }
        Err(err) => {
            return Err(crate::fs_scan::io_to_fes_error(
                &err,
                format!("failed reading '{kb_name}:{}': {err}", f.rel_path),
            ));
        }
    };
    let fallback_id = EntryId::from_rel_path(&f.rel_path);
    let parsed = match parse_entry_lenient(&raw, &fallback_id) {
        Ok(p) => p,
        Err(err) => {
            warnings.push(format!(
                "{kb_name}:{}: skipped corrupt entry: {}",
                f.rel_path, err.message
            ));
            return Ok(None);
        }
    };
    let id_str = parsed
        .fields
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&fallback_id);
    let eid = match EntryId::parse_lenient(id_str)
        .or_else(|_| EntryId::parse(&EntryId::slugify(id_str)))
    {
        Ok(id) => id,
        Err(err) => {
            warnings.push(format!(
                "{kb_name}:{}: skipped entry with invalid id '{id_str}': {}",
                f.rel_path, err.message
            ));
            return Ok(None);
        }
    };
    let content_hash = compute_blake3_hex(raw.as_bytes());
    Ok(Some((content_hash, parsed, eid)))
}

/// Returns `true` when `idx_entry` already holds a primary row for `(kb, id)` at a
/// lexicographically earlier KB-relative path (Option A deterministic duplicate tie-breaking).
pub(crate) fn has_earlier_indexed_path(
    tx: &Transaction<'_>,
    kb: &str,
    id: &str,
    rel_path: &str,
) -> bool {
    tx.query_row(
        "SELECT rel_path FROM idx_entry WHERE kb = ?1 AND id = ?2",
        params![kb, id],
        |r| r.get::<_, String>(0),
    )
    .is_ok_and(|existing| existing.as_str() < rel_path)
}

pub(crate) fn collect_supported_meta_files(
    src: &KbDiskSource<'_>,
) -> Result<Vec<DiskFileStat>, FesError> {
    if src.schema.has_unsupported_meta_format() {
        Ok(Vec::new())
    } else {
        collect_meta_files(src.root_dir)
    }
}

pub(crate) fn stats_with_warnings(
    kb: &str,
    manifest_warn: Option<String>,
    meta_warn: Option<String>,
) -> KbSyncStats {
    let mut stats = KbSyncStats::default();
    if let Some(msg) = manifest_warn {
        stats
            .warnings
            .push(format!("{kb}:.kb/artifacts/manifest.jsonl: {msg}"));
    }
    if let Some(msg) = meta_warn {
        stats.warnings.push(msg);
    }
    stats
}

pub(crate) fn compute_schema_hash(schema_raw: &str, known_kbs: &[String]) -> String {
    let schema_digest = compute_blake3_hex(schema_raw.as_bytes());
    let mut kbs_buf = String::new();
    for kb in known_kbs {
        kbs_buf.push_str(kb);
        kbs_buf.push('\0');
    }
    let kbs_digest = compute_blake3_hex(kbs_buf.as_bytes());
    let short_kbs: String = kbs_digest
        .strip_prefix("blake3:")
        .unwrap_or(&kbs_digest)
        .chars()
        .take(16)
        .collect();
    format!("v4-fts3-meta1-links1:{schema_digest}:{short_kbs}")
}

/// Indexes Format-1 `links:` list-of-objects frontmatter entries directly into `idx_edge`
/// without requiring migration or frontmatter rewrites.
pub(crate) fn index_format1_links(
    tx: &Transaction<'_>,
    kb_name: &str,
    schema: &KbSchema,
    entry_id: &str,
    parsed: &ParsedEntry,
    seen_typed_edges: &mut BTreeSet<(String, String, String)>,
) -> Result<(), FesError> {
    let Some(items) = parsed
        .fields
        .get("links")
        .and_then(serde_json::Value::as_array)
    else {
        return Ok(());
    };
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(target_raw) = obj
            .get("target")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let relation = obj
            .get("relation")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("related");
        let explicit_kb = obj
            .get("kb")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let (target_kb_opt, raw_id) = split_entry_ref(target_raw);
        let dst_kb = explicit_kb.or(target_kb_opt).unwrap_or(kb_name);
        let dst_id = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
        if dst_id.is_empty() {
            continue;
        }
        let edge_key = (relation.to_owned(), dst_kb.to_owned(), dst_id.to_owned());
        if !seen_typed_edges.insert(edge_key) {
            continue;
        }
        let role_str = schema
            .relations
            .get(relation)
            .and_then(|rel| rel.effective_epistemic_role(relation))
            .or_else(|| default_epistemic_role(relation))
            .map(epistemic_role_str);
        tx.execute(
            "INSERT INTO idx_edge (
                src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id,
                src_role, dst_role, weight, epistemic_role, source_kind
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, NULL, NULL, ?6, 'links')",
            params![kb_name, entry_id, relation, dst_kb, dst_id, role_str],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}
