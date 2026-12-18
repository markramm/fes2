use crate::fs_scan::{
    collect_artifact_manifest_stat, collect_markdown_files, load_artifact_superseded_layers,
    DiskFileStat,
};
use crate::protocol_store::purge_kb_protocol_rows;
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::{delete_entry_rows, index_single_md_file, sql_err};
use crate::sync_links::{
    begin_immediate_sync_tx, collect_prev_md_ids, collect_supported_meta_files,
    compute_changed_paths, compute_schema_hash, insert_meta_records, resolve_hashed_meta_entry_id,
    stats_with_warnings,
};
use fes2_model::{EntryId, FesError, KbSchema, SupersededLayerIndex};
use rusqlite::{params, Connection, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct KbDiskSource<'a> {
    pub kb_name: &'a str,
    pub root_dir: &'a Path,
    pub schema: &'a KbSchema,
    pub schema_raw: &'a str,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KbSyncStats {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub changed_ids: Vec<String>,
    pub removed_ids: Vec<String>,
    pub changed_paths: Vec<String>,
    pub warnings: Vec<String>,
}

impl SqliteIndex {
    /// Incrementally synchronizes SQLite derived tables against disk `.md` and `.kb/meta/*.jsonl` files.
    /// Performs a read-only snapshot comparison first and acquires ZERO `BEGIN IMMEDIATE` writer locks
    /// when nothing changed on disk.
    pub fn sync_kb(&mut self, src: &KbDiskSource<'_>) -> Result<KbSyncStats, FesError> {
        let has_rtree = self.has_rtree_support();
        let meta_warning = src.schema.unsupported_meta_format_warning(src.kb_name);
        let md_files = collect_markdown_files(src.root_dir, src.schema)?;
        let meta_files = collect_supported_meta_files(src)?;
        let (manifest_stat, manifest_warning) = collect_artifact_manifest_stat(src.root_dir)?;
        let pre_registered_kbs = self.known_library_kbs.clone();

        // Read-only pre-flight check: skip BEGIN IMMEDIATE entirely when disk matches index.
        if is_ro_snapshot_unchanged(
            &self.conn,
            src,
            &pre_registered_kbs,
            (&md_files, &meta_files, manifest_stat.as_ref()),
        )? {
            return Ok(stats_with_warnings(
                src.kb_name,
                manifest_warning,
                meta_warning,
            ));
        }

        self.record_write_tx();
        let tx = begin_immediate_sync_tx(&mut self.conn)?;
        let known_kbs = collect_known_kbs(&tx, &pre_registered_kbs, src.kb_name)?;
        let schema_hash = compute_schema_hash(src.schema_raw, &known_kbs);
        let prev_schema_hash = query_kb_schema_hash(&tx, src.kb_name);
        let force_full = prev_schema_hash.as_deref() != Some(schema_hash.as_str());
        let prev_stats = load_stored_file_stats(&tx, src.kb_name)?;
        if !force_full
            && is_kb_unchanged(&md_files, &meta_files, manifest_stat.as_ref(), &prev_stats)
        {
            tx.commit().map_err(sql_err)?;
            return Ok(stats_with_warnings(
                src.kb_name,
                manifest_warning,
                meta_warning,
            ));
        }
        let prev_md_ids = collect_prev_md_ids(&prev_stats);
        let mut stats = stats_with_warnings(src.kb_name, manifest_warning, meta_warning);
        stats.changed_paths = compute_changed_paths(
            force_full && prev_schema_hash.is_some(),
            &md_files,
            &meta_files,
            manifest_stat.as_ref(),
            &prev_stats,
        );
        let stored_stats = if force_full {
            reset_kb_schema_state(&tx, src, &schema_hash, has_rtree)?;
            BTreeMap::new()
        } else {
            prev_stats
        };
        let mut dirty_entry_ids = BTreeSet::new();
        remove_deleted_files(
            &tx,
            src.kb_name,
            (&md_files, &meta_files),
            &stored_stats,
            (&mut stats, &mut dirty_entry_ids),
        )?;
        sync_meta_files(
            &tx,
            src.kb_name,
            force_full,
            &meta_files,
            &stored_stats,
            (&mut dirty_entry_ids, &mut stats.warnings),
        )?;
        sync_artifact_manifest_stat(
            &tx,
            src.kb_name,
            force_full,
            manifest_stat.as_ref(),
            &stored_stats,
            &mut dirty_entry_ids,
        )?;
        let superseded_layers = load_artifact_superseded_layers(
            src.kb_name,
            manifest_stat.as_ref(),
            &mut stats.warnings,
        );
        sync_markdown_files(
            &tx,
            src,
            (has_rtree, force_full),
            (&md_files, &stored_stats, &known_kbs, &superseded_layers),
            (&prev_md_ids, &mut dirty_entry_ids, &mut stats),
        )?;
        tx.commit().map_err(sql_err)?;
        Ok(stats)
    }
}

fn reset_kb_schema_state(
    tx: &Transaction<'_>,
    src: &KbDiskSource<'_>,
    schema_hash: &str,
    has_rtree: bool,
) -> Result<(), FesError> {
    purge_kb_derived_rows(tx, src.kb_name, has_rtree)?;
    sync_relation_meta(tx, src.kb_name, src.schema)?;
    tx.execute(
        "INSERT OR REPLACE INTO idx_kb_state (kb, root_path, schema_hash) VALUES (?1, ?2, ?3)",
        params![
            src.kb_name,
            src.root_dir.to_string_lossy().as_ref(),
            schema_hash
        ],
    )
    .map_err(sql_err)?;
    Ok(())
}

fn is_ro_snapshot_unchanged(
    conn: &Connection,
    src: &KbDiskSource<'_>,
    pre_registered_kbs: &BTreeSet<String>,
    (md_files, meta_files, manifest_stat): (
        &[DiskFileStat],
        &[DiskFileStat],
        Option<&DiskFileStat>,
    ),
) -> Result<bool, FesError> {
    let ro_known_kbs = collect_known_kbs(conn, pre_registered_kbs, src.kb_name)?;
    let ro_expected_hash = compute_schema_hash(src.schema_raw, &ro_known_kbs);
    if query_kb_schema_hash(conn, src.kb_name).as_deref() != Some(ro_expected_hash.as_str()) {
        return Ok(false);
    }
    let ro_stats = load_stored_file_stats(conn, src.kb_name)?;
    Ok(is_kb_unchanged(
        md_files,
        meta_files,
        manifest_stat,
        &ro_stats,
    ))
}

fn sync_markdown_files(
    tx: &Transaction<'_>,
    src: &KbDiskSource<'_>,
    (has_rtree, force_full): (bool, bool),
    (md_files, stored_stats, known_kbs, superseded_layers): (
        &[DiskFileStat],
        &BTreeMap<String, StoredFileStat>,
        &[String],
        &SupersededLayerIndex,
    ),
    (prev_md_ids, dirty_entry_ids, stats): (
        &BTreeSet<String>,
        &mut BTreeSet<String>,
        &mut KbSyncStats,
    ),
) -> Result<(), FesError> {
    let mut deleted_ids = BTreeSet::new();
    let mut reindexed_ids = BTreeSet::new();
    if !force_full {
        // Pass 1: collect all old entry_ids of changed files before deleting any rows,
        // so ID swaps (a: x->y, b: y->z) and duplicate-ID fixes never wipe surviving rows.
        for f in md_files {
            if let Some(st) = stored_stats.get(&f.rel_path) {
                let stat_changed = st.mtime_ns != f.mtime_ns || st.size != f.size;
                if stat_changed && !st.entry_id.is_empty() {
                    dirty_entry_ids.insert(st.entry_id.clone());
                }
            }
        }
        for dirty_id in dirty_entry_ids.iter() {
            delete_entry_rows(tx, src.kb_name, dirty_id, has_rtree)?;
            deleted_ids.insert(dirty_id.clone());
        }
    }

    // Pass 2: re-index every changed file and every surviving file sharing a dirty entry_id.
    for f in md_files {
        let cached = stored_stats.get(&f.rel_path);
        let md_unchanged = !force_full
            && cached.is_some_and(|st| {
                st.mtime_ns == f.mtime_ns
                    && st.size == f.size
                    && !dirty_entry_ids.contains(&st.entry_id)
            });
        if md_unchanged {
            continue;
        }
        if let Some(indexed_id) = index_single_md_file(
            tx,
            src,
            f,
            &mut deleted_ids,
            has_rtree,
            (known_kbs, superseded_layers, &mut stats.warnings),
        )? {
            dirty_entry_ids.insert(indexed_id.clone());
            reindexed_ids.insert(indexed_id.clone());
            upsert_file_stat(tx, src.kb_name, f, "md", &indexed_id)?;
            stats.files_indexed += 1;
        } else {
            upsert_file_stat(tx, src.kb_name, f, "corrupt", "")?;
        }
    }
    stats.removed_ids = if force_full {
        prev_md_ids.difference(&reindexed_ids).cloned().collect()
    } else {
        deleted_ids
            .intersection(prev_md_ids)
            .filter(|id| !reindexed_ids.contains(*id))
            .cloned()
            .collect()
    };
    stats.changed_ids = reindexed_ids.into_iter().collect();
    Ok(())
}

fn query_kb_schema_hash(conn: &Connection, kb_name: &str) -> Option<String> {
    conn.query_row(
        "SELECT schema_hash FROM idx_kb_state WHERE kb = ?1",
        params![kb_name],
        |r| r.get(0),
    )
    .ok()
}

fn collect_known_kbs(
    conn: &Connection,
    pre_registered: &BTreeSet<String>,
    current_kb: &str,
) -> Result<Vec<String>, FesError> {
    if !pre_registered.is_empty() {
        let mut kbs: BTreeSet<String> = pre_registered.clone();
        kbs.insert(current_kb.to_owned());
        return Ok(kbs.into_iter().collect());
    }
    let mut kbs = BTreeSet::new();
    kbs.insert(current_kb.to_owned());
    let mut stmt = conn
        .prepare("SELECT kb FROM idx_kb_state")
        .map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    for row in rows {
        kbs.insert(row.map_err(sql_err)?);
    }
    Ok(kbs.into_iter().collect())
}

fn is_kb_unchanged(
    md_files: &[DiskFileStat],
    meta_files: &[DiskFileStat],
    manifest_stat: Option<&DiskFileStat>,
    stored: &BTreeMap<String, StoredFileStat>,
) -> bool {
    let expected_len = md_files.len() + meta_files.len() + usize::from(manifest_stat.is_some());
    if stored.len() != expected_len {
        return false;
    }
    let manifest_ok = match manifest_stat {
        Some(ms) => stored
            .get(&ms.rel_path)
            .is_some_and(|st| st.mtime_ns == ms.mtime_ns && st.size == ms.size),
        None => true,
    };
    manifest_ok
        && md_files.iter().all(|f| {
            stored
                .get(&f.rel_path)
                .is_some_and(|st| st.mtime_ns == f.mtime_ns && st.size == f.size)
        })
        && meta_files.iter().all(|mf| {
            stored
                .get(&mf.rel_path)
                .is_some_and(|st| st.mtime_ns == mf.mtime_ns && st.size == mf.size)
        })
}

fn sync_artifact_manifest_stat(
    tx: &Transaction<'_>,
    kb: &str,
    force_full: bool,
    manifest_stat: Option<&DiskFileStat>,
    stored_stats: &BTreeMap<String, StoredFileStat>,
    dirty_entry_ids: &mut BTreeSet<String>,
) -> Result<(), FesError> {
    const MANIFEST_REL: &str = ".kb/artifacts/manifest.jsonl";
    let changed = match (manifest_stat, stored_stats.get(MANIFEST_REL)) {
        (Some(ms), Some(st)) => force_full || st.mtime_ns != ms.mtime_ns || st.size != ms.size,
        (Some(_), None) | (None, Some(_)) => true,
        (None, None) => false,
    };
    if !changed {
        return Ok(());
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
    if !force_full {
        let mut stmt = tx
            .prepare("SELECT DISTINCT id FROM idx_meta_record WHERE kb = ?1")
            .map_err(sql_err)?;
        let rows = stmt
            .query_map(params![kb], |r| r.get::<_, String>(0))
            .map_err(sql_err)?;
        for row in rows {
            dirty_entry_ids.insert(row.map_err(sql_err)?);
        }
    }
    Ok(())
}

fn remove_deleted_files(
    tx: &Transaction<'_>,
    kb: &str,
    (md_files, meta_files): (&[DiskFileStat], &[DiskFileStat]),
    stored_stats: &BTreeMap<String, StoredFileStat>,
    (stats, dirty_entry_ids): (&mut KbSyncStats, &mut BTreeSet<String>),
) -> Result<(), FesError> {
    let mut current_rel_paths = BTreeSet::new();
    for f in md_files {
        current_rel_paths.insert(f.rel_path.as_str());
    }
    for mf in meta_files {
        current_rel_paths.insert(mf.rel_path.as_str());
    }
    for (old_rel, st) in stored_stats {
        if st.kind == "artifact_manifest" {
            continue;
        }
        if !current_rel_paths.contains(old_rel.as_str()) {
            tx.execute(
                "DELETE FROM idx_file_stat WHERE kb = ?1 AND rel_path = ?2",
                params![kb, old_rel],
            )
            .map_err(sql_err)?;
            if st.kind == "md" {
                if !st.entry_id.is_empty() {
                    dirty_entry_ids.insert(st.entry_id.clone());
                }
                stats.files_removed += 1;
            } else if !st.entry_id.is_empty() {
                tx.execute(
                    "DELETE FROM idx_meta_record WHERE kb = ?1 AND id = ?2",
                    params![kb, st.entry_id],
                )
                .map_err(sql_err)?;
                tx.execute(
                    "DELETE FROM idx_durable_claim WHERE kb = ?1 AND id = ?2",
                    params![kb, st.entry_id],
                )
                .map_err(sql_err)?;
                dirty_entry_ids.insert(st.entry_id.clone());
            }
        }
    }
    Ok(())
}

fn sync_meta_files(
    tx: &Transaction<'_>,
    kb: &str,
    force_full: bool,
    meta_files: &[DiskFileStat],
    stored_stats: &BTreeMap<String, StoredFileStat>,
    (dirty_entry_ids, warnings): (&mut BTreeSet<String>, &mut Vec<String>),
) -> Result<(), FesError> {
    for mf in meta_files {
        let unchanged = !force_full
            && stored_stats
                .get(&mf.rel_path)
                .is_some_and(|st| st.mtime_ns == mf.mtime_ns && st.size == mf.size);
        if unchanged {
            continue;
        }
        let Some(fname) = mf.abs_path.file_name().and_then(|n| n.to_str()) else {
            warnings.push(format!(
                "{kb}:{}: skipped meta file with non-UTF-8 name",
                mf.rel_path
            ));
            upsert_file_stat(tx, kb, mf, "corrupt_meta", "")?;
            continue;
        };
        let eid_str = if let Some(stored_id) = stored_stats
            .get(&mf.rel_path)
            .map(|st| st.entry_id.as_str())
            .filter(|id| {
                !id.is_empty()
                    && EntryId::parse_lenient(id)
                        .is_ok_and(|parsed| parsed.encoded_meta_filename() == fname)
            }) {
            stored_id.to_owned()
        } else if EntryId::is_hashed_meta_filename(fname) {
            if let Some(matched) = resolve_hashed_meta_entry_id(tx, kb, fname) {
                matched
            } else if let Ok(eid) = EntryId::from_encoded_meta_filename(fname) {
                eid.as_str().to_owned()
            } else {
                warnings.push(format!(
                    "{kb}:{}: skipped meta file with invalid encoded entry id",
                    mf.rel_path
                ));
                upsert_file_stat(tx, kb, mf, "corrupt_meta", "")?;
                continue;
            }
        } else {
            let Ok(eid) = EntryId::from_encoded_meta_filename(fname) else {
                warnings.push(format!(
                    "{kb}:{}: skipped meta file with invalid encoded entry id",
                    mf.rel_path
                ));
                upsert_file_stat(tx, kb, mf, "corrupt_meta", "")?;
                continue;
            };
            eid.as_str().to_owned()
        };
        dirty_entry_ids.insert(eid_str.clone());
        tx.execute(
            "DELETE FROM idx_meta_record WHERE kb = ?1 AND id = ?2",
            params![kb, &eid_str],
        )
        .map_err(sql_err)?;
        tx.execute(
            "DELETE FROM idx_durable_claim WHERE kb = ?1 AND id = ?2",
            params![kb, &eid_str],
        )
        .map_err(sql_err)?;
        let kind = match crate::fs_scan::read_file_nofollow_to_bytes(&mf.abs_path) {
            Ok(raw) => {
                let ledger = fes2_model::parse_meta_jsonl_bytes_tolerant(&raw);
                insert_meta_records(tx, kb, &eid_str, &ledger.active_records)?;
                crate::durable_claim_store::upsert_durable_claim_for_entry(
                    tx,
                    kb,
                    &eid_str,
                    &ledger.active_records,
                )?;
                if let Some(first) = ledger.skipped_lines.first() {
                    warnings.push(format!(
                        "{kb}:{}: corrupt meta ledger ({} malformed line(s); first at line {}: {})",
                        mf.rel_path,
                        ledger.skipped_lines.len(),
                        first.line_number,
                        first.error
                    ));
                    "corrupt_meta"
                } else {
                    "meta"
                }
            }
            Err(err) => {
                warnings.push(format!(
                    "{kb}:{}: unreadable meta ledger: {err}",
                    mf.rel_path
                ));
                "corrupt_meta"
            }
        };
        upsert_file_stat(tx, kb, mf, kind, &eid_str)?;
    }
    Ok(())
}

fn sync_relation_meta(tx: &Transaction<'_>, kb: &str, schema: &KbSchema) -> Result<(), FesError> {
    tx.execute("DELETE FROM idx_relation_meta WHERE kb = ?1", params![kb])
        .map_err(sql_err)?;
    for (rel_name, rel_spec) in &schema.relations {
        let topo = rel_spec.effective_topology(rel_name).as_str();
        let parent = rel_spec.parent.map(|p| p.as_str());
        tx.execute(
            "INSERT INTO idx_relation_meta (kb, relation, topology, parent) VALUES (?1, ?2, ?3, ?4)",
            params![kb, rel_name, topo, parent],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

fn purge_kb_derived_rows(tx: &Transaction<'_>, kb: &str, has_rtree: bool) -> Result<(), FesError> {
    tx.execute(
        "DELETE FROM idx_fts WHERE rowid IN (SELECT entry_rowid FROM idx_entry WHERE kb = ?1)",
        params![kb],
    )
    .map_err(sql_err)?;
    for sql in [
        "DELETE FROM idx_file_stat WHERE kb = ?1",
        "DELETE FROM idx_entry WHERE kb = ?1",
        "DELETE FROM idx_field_scalar WHERE kb = ?1",
        "DELETE FROM idx_field_list WHERE kb = ?1",
        "DELETE FROM idx_edge WHERE (via_kb IS NULL AND src_kb = ?1) OR via_kb = ?1",
        "DELETE FROM idx_relation_meta WHERE kb = ?1",
        "DELETE FROM idx_span WHERE kb = ?1",
        "DELETE FROM idx_meta_record WHERE kb = ?1",
        "DELETE FROM idx_durable_claim WHERE kb = ?1",
    ] {
        tx.execute(sql, params![kb]).map_err(sql_err)?;
    }
    purge_kb_protocol_rows(tx, kb, has_rtree)?;
    Ok(())
}

#[derive(Clone)]
pub(crate) struct StoredFileStat {
    pub(crate) kind: String,
    pub(crate) entry_id: String,
    pub(crate) mtime_ns: i64,
    pub(crate) size: i64,
}

fn load_stored_file_stats(
    conn: &Connection,
    kb: &str,
) -> Result<BTreeMap<String, StoredFileStat>, FesError> {
    let mut stmt = conn
        .prepare("SELECT rel_path, kind, entry_id, mtime_ns, size FROM idx_file_stat WHERE kb = ?1")
        .map_err(sql_err)?;
    let rows = stmt
        .query_map(params![kb], |r| {
            Ok((
                r.get::<_, String>(0)?,
                StoredFileStat {
                    kind: r.get(1)?,
                    entry_id: r.get(2)?,
                    mtime_ns: r.get(3)?,
                    size: r.get(4)?,
                },
            ))
        })
        .map_err(sql_err)?;
    let mut out = BTreeMap::new();
    for item in rows {
        let (rel, st) = item.map_err(sql_err)?;
        out.insert(rel, st);
    }
    Ok(out)
}

fn upsert_file_stat(
    tx: &Transaction<'_>,
    kb: &str,
    stat: &DiskFileStat,
    kind: &str,
    entry_id: &str,
) -> Result<(), FesError> {
    tx.execute(
        "INSERT OR REPLACE INTO idx_file_stat (kb, rel_path, kind, entry_id, mtime_ns, size)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![kb, stat.rel_path, kind, entry_id, stat.mtime_ns, stat.size],
    )
    .map_err(sql_err)?;
    Ok(())
}
