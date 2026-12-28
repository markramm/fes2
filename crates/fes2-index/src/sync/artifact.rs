//! Tracks `.kb/artifacts/manifest.jsonl` during sync.
//!
//! A manifest record can supersede an artifact layer, which turns verifications that cite the
//! layer stale. When the manifest changes, the entries whose verifications cite an affected source
//! or layer hash are marked for re-indexing.

use crate::fs_scan::{read_file_nofollow_to_string, DiskFileStat};
use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use crate::sync::{upsert_file_stat, StoredFileStat};
use fes2_model::{
    compute_superseded_layers, normalize_sha256_ref, parse_artifact_manifest_jsonl,
    ArtifactLayerRecord, FesError, SupersededLayerIndex,
};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection, Transaction};
use std::collections::{BTreeMap, BTreeSet};

const MANIFEST_REL: &str = ".kb/artifacts/manifest.jsonl";
const HASH_CHUNK_SIZE: usize = 200;

const NORM_LAYER_SQL: &str = "CASE
    WHEN LOWER(TRIM(layer_hash)) LIKE 'sha256:%' THEN LOWER(TRIM(layer_hash))
    ELSE 'sha256:' || LOWER(TRIM(layer_hash))
END";

const NORM_SOURCE_SQL: &str = "CASE
    WHEN LOWER(TRIM(source_hash)) LIKE 'sha256:%' THEN LOWER(TRIM(source_hash))
    ELSE 'sha256:' || LOWER(TRIM(source_hash))
END";

pub(crate) fn sync_and_load_artifact_manifest(
    tx: &Transaction<'_>,
    kb: &str,
    force_full: bool,
    manifest_stat: Option<&DiskFileStat>,
    stored_stats: &BTreeMap<String, StoredFileStat>,
    (dirty_entry_ids, warnings): (&mut BTreeSet<String>, &mut Vec<String>),
) -> Result<SupersededLayerIndex, FesError> {
    let loaded = load_manifest_records(kb, manifest_stat, warnings);
    let next_sup = match loaded.as_ref() {
        Some((_, records)) => compute_superseded_layers(records),
        None => SupersededLayerIndex::default(),
    };
    let prev_stat = stored_stats.get(MANIFEST_REL);
    let changed = match (manifest_stat, prev_stat) {
        (Some(ms), Some(st)) => force_full || st.mtime_ns != ms.mtime_ns || st.size != ms.size,
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    if !changed {
        return Ok(next_sup);
    }
    if let Some(ms) = manifest_stat {
        upsert_file_stat(tx, kb, ms, "artifact_manifest", "")?;
    } else {
        tx.execute(
            "DELETE FROM idx_file_stat WHERE kb = ?1 AND rel_path = ?2",
            params![kb, MANIFEST_REL],
        )
        .map_err(sql_err)?;
    }
    if force_full {
        return Ok(next_sup);
    }

    if let Some((affected_sources, affected_layers)) =
        try_compute_append_hash_delta(prev_stat, loaded.as_ref(), &next_sup)
    {
        if !affected_sources.is_empty() || !affected_layers.is_empty() {
            mark_dirty_by_verification_hashes(
                tx,
                kb,
                &affected_sources,
                &affected_layers,
                dirty_entry_ids,
            )?;
        }
    } else {
        mark_dirty_on_manifest_rewrite(tx, kb, &next_sup, dirty_entry_ids)?;
    }
    Ok(next_sup)
}

fn load_manifest_records(
    kb: &str,
    manifest_stat: Option<&DiskFileStat>,
    warnings: &mut Vec<String>,
) -> Option<(String, Vec<ArtifactLayerRecord>)> {
    let stat = manifest_stat?;
    let raw = match read_file_nofollow_to_string(&stat.abs_path) {
        Ok(raw) => raw,
        Err(err) => {
            warnings.push(format!(
                "{kb}:{}: unreadable artifact manifest: {err}",
                stat.rel_path
            ));
            return None;
        }
    };
    match parse_artifact_manifest_jsonl(&raw) {
        Ok(records) => Some((raw, records)),
        Err(err) => {
            warnings.push(format!(
                "{kb}:{}: corrupt artifact manifest: {}",
                stat.rel_path, err.message
            ));
            None
        }
    }
}

fn try_compute_append_hash_delta(
    prev_stat: Option<&StoredFileStat>,
    loaded: Option<&(String, Vec<ArtifactLayerRecord>)>,
    next_sup: &SupersededLayerIndex,
) -> Option<(Vec<String>, Vec<String>)> {
    let (raw, all_records) = loaded?;
    let prev_len = match prev_stat {
        Some(st) => usize::try_from(st.size).ok()?,
        None => 0,
    };
    if prev_len >= raw.len() || !raw.is_char_boundary(prev_len) {
        return None;
    }
    let prev_records = if prev_len == 0 {
        Vec::new()
    } else {
        parse_artifact_manifest_jsonl(&raw[..prev_len]).ok()?
    };
    if !all_records.starts_with(&prev_records) {
        return None;
    }
    let prev_sup = compute_superseded_layers(&prev_records);
    let mut sources = BTreeSet::new();
    let mut layers = BTreeSet::new();
    for ((src, layer), next_rep) in next_sup.by_source_and_layer() {
        if prev_sup
            .by_source_and_layer()
            .get(&(src.clone(), layer.clone()))
            != Some(next_rep)
        {
            sources.insert(src.clone());
            layers.insert(layer.clone());
        }
    }
    for (src, layer) in prev_sup.by_source_and_layer().keys() {
        if !next_sup
            .by_source_and_layer()
            .contains_key(&(src.clone(), layer.clone()))
        {
            sources.insert(src.clone());
            layers.insert(layer.clone());
        }
    }
    Some((sources.into_iter().collect(), layers.into_iter().collect()))
}

fn mark_dirty_by_verification_hashes(
    conn: &Connection,
    kb: &str,
    source_hashes: &[String],
    layer_hashes: &[String],
    dirty_entry_ids: &mut BTreeSet<String>,
) -> Result<(), FesError> {
    let norm_sources = normalize_hash_slice(source_hashes);
    let norm_layers = normalize_hash_slice(layer_hashes);
    for chunk in norm_layers.chunks(HASH_CHUNK_SIZE) {
        query_verification_ids_single_col(
            conn,
            kb,
            "layer_hash",
            NORM_LAYER_SQL,
            chunk,
            dirty_entry_ids,
        )?;
    }
    for chunk in norm_sources.chunks(HASH_CHUNK_SIZE) {
        query_verification_ids_single_col(
            conn,
            kb,
            "source_hash",
            NORM_SOURCE_SQL,
            chunk,
            dirty_entry_ids,
        )?;
    }
    Ok(())
}

fn query_verification_ids_single_col(
    conn: &Connection,
    kb: &str,
    raw_col: &str,
    norm_expr: &str,
    hashes: &[String],
    dirty_entry_ids: &mut BTreeSet<String>,
) -> Result<(), FesError> {
    if hashes.is_empty() {
        return Ok(());
    }
    let ph = vec!["?"; hashes.len()].join(", ");
    let sql = format!(
        "SELECT DISTINCT id FROM idx_verification
         WHERE kb = ? AND {raw_col} IS NOT NULL AND ({norm_expr}) IN ({ph})"
    );
    let mut args = Vec::with_capacity(1 + hashes.len());
    args.push(SqlValue::Text(kb.to_owned()));
    for h in hashes {
        args.push(SqlValue::Text(h.clone()));
    }
    let mut stmt = conn.prepare(&sql).map_err(sql_err)?;
    let rows = stmt
        .query_map(params_from_iter(args), |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    for row in rows {
        dirty_entry_ids.insert(row.map_err(sql_err)?);
    }
    Ok(())
}

fn mark_dirty_on_manifest_rewrite(
    conn: &Connection,
    kb: &str,
    next_sup: &SupersededLayerIndex,
    dirty_entry_ids: &mut BTreeSet<String>,
) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, source_hash, layer_hash, state
             FROM idx_verification
             WHERE kb = ?1 AND layer_hash IS NOT NULL",
        )
        .map_err(sql_err)?;
    let rows = stmt
        .query_map(params![kb], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(sql_err)?;
    for row in rows {
        let (id, src_opt, layer, state) = row.map_err(sql_err)?;
        let is_sup = next_sup
            .replacement_for(src_opt.as_deref(), &layer)
            .is_some();
        if (is_sup && state == "fresh") || (!is_sup && state == "stale") {
            dirty_entry_ids.insert(id);
        }
    }
    Ok(())
}

fn normalize_hash_slice(hashes: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for raw in hashes {
        let norm = normalize_sha256_ref(raw).unwrap_or_else(|_| raw.trim().to_ascii_lowercase());
        if !norm.is_empty() {
            set.insert(norm);
        }
    }
    set.into_iter().collect()
}

impl SqliteIndex {
    /// Returns `(id, rel_path)` for indexed entries in `kb` that have at least one verification row
    /// matching any of `source_hashes` or `layer_hashes`.
    pub fn list_verification_entries_by_hashes(
        &self,
        kb: &str,
        source_hashes: &[String],
        layer_hashes: &[String],
    ) -> Result<Vec<(String, String)>, FesError> {
        let mut matched_ids = BTreeSet::new();
        mark_dirty_by_verification_hashes(
            &self.conn,
            kb,
            source_hashes,
            layer_hashes,
            &mut matched_ids,
        )?;
        if matched_ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids_vec: Vec<String> = matched_ids.into_iter().collect();
        let mut out = Vec::with_capacity(ids_vec.len());
        for chunk in ids_vec.chunks(HASH_CHUNK_SIZE) {
            let ph = vec!["?"; chunk.len()].join(", ");
            let sql = format!(
                "SELECT id, rel_path FROM idx_entry WHERE kb = ? AND id IN ({ph}) ORDER BY id ASC"
            );
            let mut args = Vec::with_capacity(1 + chunk.len());
            args.push(SqlValue::Text(kb.to_owned()));
            for id in chunk {
                args.push(SqlValue::Text(id.clone()));
            }
            let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
            let rows = stmt
                .query_map(params_from_iter(args), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(sql_err)?;
            for row in rows {
                out.push(row.map_err(sql_err)?);
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}
