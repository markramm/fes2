//! Sync helpers for graph edges and meta records. Edges come from `ref` and `ref_list` fields and
//! from a frontmatter `links:` list of `{target, relation, kb?, note?}` objects.
//!
//! Also reads and parses an entry file for sync, hashes the schema, inserts `.kb/meta/` records,
//! and lists the paths that changed since the last sync.

use crate::fs_scan::{collect_meta_files, DiskFileStat};
use crate::sync::entry::{epistemic_role_str, sql_err};
use crate::sync::{KbDiskSource, KbSyncStats, StoredFileStat};
use fes2_model::{
    default_epistemic_role, split_entry_ref, EntryId, ErrorCode, FesError, FieldItemSpec,
    FieldSpec, FieldType, KbSchema,
};
use fes2_patch::{compute_blake3_hex, parse_entry_lenient, ParsedEntry};
use rusqlite::{params, Connection, Transaction, TransactionBehavior};
use std::collections::{BTreeMap, BTreeSet};

/// Upper bound on schema/value recursion depth while extracting nested `ref` / `ref_list` edges.
pub(crate) const MAX_NESTED_REF_DEPTH: usize = 32;

pub(crate) struct EdgeIndexState<'a> {
    pub(crate) kb_name: &'a str,
    pub(crate) schema: &'a KbSchema,
    pub(crate) entry_id: &'a str,
    pub(crate) seen_typed_edges: BTreeSet<(String, String, String)>,
}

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
    let explicit_id = parsed
        .fields
        .get("id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let eid = match explicit_id {
        Some(raw_id) => match EntryId::parse_lenient(raw_id) {
            Ok(id) => id,
            Err(err) => {
                warnings.push(format!(
                    "{kb_name}:{}: skipped entry with invalid explicit id '{raw_id}': {}",
                    f.rel_path, err.message
                ));
                return Ok(None);
            }
        },
        None => match EntryId::parse_lenient(&fallback_id)
            .or_else(|_| EntryId::parse(&EntryId::slugify(&fallback_id)))
        {
            Ok(id) => id,
            Err(err) => {
                warnings.push(format!(
                    "{kb_name}:{}: skipped entry with invalid fallback id '{fallback_id}': {}",
                    f.rel_path, err.message
                ));
                return Ok(None);
            }
        },
    };
    let content_hash = compute_blake3_hex(raw.as_bytes());
    Ok(Some((content_hash, parsed, eid)))
}

/// Returns `true` when `idx_entry` already holds a primary row for `(kb, id)` at a
/// lexicographically earlier KB-relative path. Of several files with one id, the earliest path
/// wins, so the choice does not depend on the order files are indexed in.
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
) -> Result<(Vec<DiskFileStat>, bool), FesError> {
    if src.schema.has_unsupported_meta_format() {
        Ok((Vec::new(), false))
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
    // Raise a number when its rule changes, so that indexes built under the old one are rebuilt.
    format!("v6-fts3-meta2-links3-nested1-dc1-paths2:{schema_digest}:{short_kbs}")
}

/// Recursively indexes `ref` and `ref_list` edges declared on `fspec` (top-level or nested inside
/// `object.properties` and `list.items`) into `idx_edge` with `source_kind = 'ref'`.
pub(crate) fn index_field_ref_edges(
    tx: &Transaction<'_>,
    state: &mut EdgeIndexState<'_>,
    rel_path: &str,
    fspec: &FieldSpec,
    val: &serde_json::Value,
) -> Result<(), FesError> {
    index_field_ref_edges_depth(tx, state, (rel_path, 0), fspec, val)
}

fn index_field_ref_edges_depth(
    tx: &Transaction<'_>,
    state: &mut EdgeIndexState<'_>,
    (rel_path, depth): (&str, usize),
    fspec: &FieldSpec,
    val: &serde_json::Value,
) -> Result<(), FesError> {
    if depth > MAX_NESTED_REF_DEPTH {
        return Ok(());
    }
    match fspec.field_type {
        FieldType::Ref | FieldType::RefList => {
            insert_ref_value_edges(tx, state, rel_path, val)?;
        }
        FieldType::Object if !fspec.properties.is_empty() => {
            if let Some(obj) = val.as_object() {
                for (prop_name, prop_spec) in &fspec.properties {
                    if let Some(prop_val) = obj.get(prop_name) {
                        let sub_path = format!("{rel_path}.{prop_name}");
                        index_field_ref_edges_depth(
                            tx,
                            state,
                            (&sub_path, depth + 1),
                            prop_spec,
                            prop_val,
                        )?;
                    }
                }
            }
        }
        FieldType::List => {
            if let (Some(item_spec), Some(arr)) = (&fspec.items, val.as_array()) {
                for item_val in arr {
                    index_item_ref_edges(tx, state, (rel_path, depth + 1), item_spec, item_val)?;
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
        | FieldType::Any => {}
    }
    Ok(())
}

fn index_item_ref_edges(
    tx: &Transaction<'_>,
    state: &mut EdgeIndexState<'_>,
    (rel_path, depth): (&str, usize),
    item_spec: &FieldItemSpec,
    val: &serde_json::Value,
) -> Result<(), FesError> {
    if depth > MAX_NESTED_REF_DEPTH {
        return Ok(());
    }
    match item_spec.item_type {
        FieldType::Ref | FieldType::RefList => {
            insert_ref_value_edges(tx, state, rel_path, val)?;
        }
        FieldType::Object if !item_spec.properties.is_empty() => {
            if let Some(obj) = val.as_object() {
                for (prop_name, prop_spec) in &item_spec.properties {
                    if let Some(prop_val) = obj.get(prop_name) {
                        let sub_path = format!("{rel_path}.{prop_name}");
                        index_field_ref_edges_depth(
                            tx,
                            state,
                            (&sub_path, depth + 1),
                            prop_spec,
                            prop_val,
                        )?;
                    }
                }
            }
        }
        FieldType::List => {
            if let (Some(inner_spec), Some(arr)) = (&item_spec.items, val.as_array()) {
                for inner_val in arr {
                    index_item_ref_edges(tx, state, (rel_path, depth + 1), inner_spec, inner_val)?;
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
        | FieldType::Any => {}
    }
    Ok(())
}

/// Inserts deduplicated `source_kind = 'ref'` edges for a `ref` string or `ref_list` string array.
pub(crate) fn insert_ref_value_edges(
    tx: &Transaction<'_>,
    state: &mut EdgeIndexState<'_>,
    relation: &str,
    val: &serde_json::Value,
) -> Result<(), FesError> {
    let role_str = state
        .schema
        .relations
        .get(relation)
        .and_then(|rel| rel.effective_epistemic_role(relation))
        .map(epistemic_role_str);
    for target_raw in extract_ref_strings(val) {
        let (dst_kb_opt, dst_id) = split_entry_ref(&target_raw);
        let dst_kb = dst_kb_opt.unwrap_or(state.kb_name);
        if !state.seen_typed_edges.insert((
            relation.to_owned(),
            dst_kb.to_owned(),
            dst_id.to_owned(),
        )) {
            continue;
        }
        tx.execute(
            "INSERT INTO idx_edge (
                src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id,
                src_role, dst_role, weight, epistemic_role, source_kind
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, NULL, NULL, NULL, NULL, ?6, 'ref')",
            params![
                state.kb_name,
                state.entry_id,
                relation,
                dst_kb,
                dst_id,
                role_str
            ],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

fn extract_ref_strings(val: &serde_json::Value) -> Vec<String> {
    match val {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect(),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Object(_) => Vec::new(),
    }
}

/// Indexes the frontmatter `links:` list of `{target, relation, kb?, note?}` objects into
/// `idx_edge`. The files are read as they are; nothing is rewritten.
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

pub(crate) fn resolve_hashed_meta_entry_id(
    tx: &Transaction<'_>,
    kb: &str,
    fname: &str,
) -> Option<String> {
    let mut stmt = tx
        .prepare_cached(
            "SELECT id FROM idx_entry WHERE kb = ?1 AND (length(id) > 180 OR instr(id, '/') > 0 OR instr(id, '%') > 0)",
        )
        .ok()?;
    let found = stmt
        .query_map(params![kb], |r| r.get::<_, String>(0))
        .ok()?
        .flatten()
        .find(|id| {
            EntryId::parse_lenient(id).is_ok_and(|eid| eid.encoded_meta_filename() == fname)
        });
    drop(stmt);
    found
}

pub(crate) fn insert_meta_records(
    tx: &Transaction<'_>,
    kb: &str,
    eid: &str,
    records: &[fes2_model::MetaRecord],
) -> Result<(), FesError> {
    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO idx_meta_record (kb, id, seq, record_id, ts_ns, kind, record_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .map_err(sql_err)?;
    for (seq, rec) in records.iter().enumerate() {
        let json = serde_json::to_string(rec).unwrap_or_else(|_| "{}".to_owned());
        stmt.execute(params![
            kb,
            eid,
            i64::try_from(seq).unwrap_or(0),
            rec.id,
            crate::sync::entry::dt_to_sortable_ns(rec.ts),
            rec.kind.as_str(),
            json,
        ])
        .map_err(sql_err)?;
    }
    Ok(())
}

pub(crate) fn begin_immediate_sync_tx(conn: &mut Connection) -> Result<Transaction<'_>, FesError> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to begin sync tx: {err}"),
            )
        })
}

pub(crate) fn collect_prev_md_ids(
    prev_stats: &BTreeMap<String, StoredFileStat>,
) -> BTreeSet<String> {
    prev_stats
        .values()
        .filter(|st| st.kind == "md" && !st.entry_id.is_empty())
        .map(|st| st.entry_id.clone())
        .collect()
}

pub(crate) fn compute_changed_paths(
    schema_changed: bool,
    md_files: &[DiskFileStat],
    meta_files: &[DiskFileStat],
    manifest_stat: Option<&DiskFileStat>,
    prev_stats: &BTreeMap<String, StoredFileStat>,
) -> Vec<String> {
    const MANIFEST_REL: &str = ".kb/artifacts/manifest.jsonl";
    let mut changed = BTreeSet::new();
    let mut current_paths = BTreeSet::new();
    if schema_changed {
        changed.insert("kb.yaml".to_owned());
    }
    for f in md_files.iter().chain(meta_files.iter()) {
        current_paths.insert(f.rel_path.as_str());
        let is_same = prev_stats
            .get(&f.rel_path)
            .is_some_and(|st| st.mtime_ns == f.mtime_ns && st.size == f.size);
        if !is_same {
            changed.insert(f.rel_path.clone());
        }
    }
    let manifest_changed = match (manifest_stat, prev_stats.get(MANIFEST_REL)) {
        (Some(ms), Some(st)) => st.mtime_ns != ms.mtime_ns || st.size != ms.size,
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    if manifest_changed {
        changed.insert(MANIFEST_REL.to_owned());
    }
    for (old_rel, st) in prev_stats {
        if st.kind != "artifact_manifest" && !current_paths.contains(old_rel.as_str()) {
            changed.insert(old_rel.clone());
        }
    }
    changed.into_iter().collect()
}
