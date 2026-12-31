//! Brings the index up to date with the files on disk: entries, links, artifacts and meta ledgers.

pub(crate) mod artifact;
pub mod body_links;
pub(crate) mod entry;
pub(crate) mod links;
pub(crate) mod racy;

use crate::fs_scan::{collect_artifact_manifest_stat, collect_markdown_files, DiskFileStat};
use crate::protocol::store::purge_kb_protocol_rows;
use crate::schema::sql::SqliteIndex;
use crate::sql_read::find_row;
use crate::sync::entry::{delete_entry_rows, index_single_md_file, sql_err, MdSyncContext};
use crate::sync::links::{
    begin_immediate_sync_tx, collect_prev_md_ids, collect_supported_meta_files,
    compute_changed_paths, compute_schema_hash, resolve_hashed_meta_entry_id, stats_with_warnings,
};
use crate::sync::racy::{clear_settled_hashes, recheck_racy_files};
use artifact::sync_and_load_artifact_manifest;
use fes2_model::{EntryId, FesError, KbSchema, MetaRecord};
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
    /// The `(first, last)` change-log sequence numbers written for external changes found by this sync.
    pub change_seq_span: Option<(u64, u64)>,
}

impl SqliteIndex {
    /// Incrementally synchronizes SQLite derived tables against disk `.md` and `.kb/meta/*.jsonl` files.
    /// Performs a read-only snapshot comparison first and acquires ZERO `BEGIN IMMEDIATE` writer locks
    /// when nothing changed on disk.
    pub fn sync_kb(&mut self, src: &KbDiskSource<'_>) -> Result<KbSyncStats, FesError> {
        let has_rtree = self.has_rtree_support();
        let meta_warning = src.schema.unsupported_meta_format_warning(src.kb_name);
        let md_files = collect_markdown_files(src.root_dir, src.schema)?;
        let (meta_files, meta_dir_verified) = collect_supported_meta_files(src)?;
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
        let prev_schema_hash = query_kb_schema_hash(&tx, src.kb_name)?;
        let force_full = prev_schema_hash.as_deref() != Some(schema_hash.as_str());
        let mut prev_stats = load_stored_file_stats(&tx, src.kb_name)?;
        let scanned = md_files.iter().chain(&meta_files).chain(&manifest_stat);
        let settled = recheck_racy_files(&mut prev_stats, scanned);
        clear_settled_hashes(&tx, src.kb_name, &settled)?;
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
        let dirty_meta_by_fname = sync_meta_files(
            &tx,
            src.kb_name,
            force_full,
            &meta_files,
            &stored_stats,
            (&mut dirty_entry_ids, &mut stats.warnings),
        )?;
        let superseded_layers = sync_and_load_artifact_manifest(
            &tx,
            src.kb_name,
            force_full,
            manifest_stat.as_ref(),
            &stored_stats,
            (&mut dirty_entry_ids, &mut stats.warnings),
        )?;
        let known_meta_fnames = collect_meta_fnames(&meta_files);
        let md_ctx = MdSyncContext {
            known_kbs: &known_kbs,
            superseded_layers: &superseded_layers,
            dirty_meta_by_fname: &dirty_meta_by_fname,
            known_meta_fnames: &known_meta_fnames,
            meta_dir_verified,
        };
        sync_markdown_files(
            &tx,
            src,
            (has_rtree, force_full),
            (&md_files, &stored_stats, &md_ctx),
            (&prev_md_ids, &mut dirty_entry_ids, &mut stats),
        )?;
        tx.commit().map_err(sql_err)?;
        // A KB indexed for the first time has no history to report.
        if prev_schema_hash.is_some() {
            let found = self.found_changes(src.kb_name, force_full, &stats);
            // The index is already committed; a change log that cannot be written must not
            // fail the sync, or the change would never be found again.
            stats.change_seq_span = self.note_found_changes(found).ok().flatten();
        }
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
    if query_kb_schema_hash(conn, src.kb_name)?.as_deref() != Some(ro_expected_hash.as_str()) {
        return Ok(false);
    }
    let mut ro_stats = load_stored_file_stats(conn, src.kb_name)?;
    recheck_racy_files(
        &mut ro_stats,
        md_files.iter().chain(meta_files).chain(manifest_stat),
    );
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
    (md_files, stored_stats, md_ctx): (
        &[DiskFileStat],
        &BTreeMap<String, StoredFileStat>,
        &MdSyncContext<'_>,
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
            (md_ctx, &mut stats.warnings),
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

fn query_kb_schema_hash(conn: &Connection, kb_name: &str) -> Result<Option<String>, FesError> {
    find_row(
        conn,
        "SELECT schema_hash FROM idx_kb_state WHERE kb = ?1",
        params![kb_name],
        |r| r.get(0),
    )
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

fn collect_meta_fnames(meta_files: &[DiskFileStat]) -> BTreeSet<String> {
    meta_files
        .iter()
        .filter_map(|mf| mf.abs_path.file_name().and_then(|n| n.to_str()))
        .map(str::to_owned)
        .collect()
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
) -> Result<BTreeMap<String, Vec<MetaRecord>>, FesError> {
    let mut parsed_by_fname = BTreeMap::new();
    for mf in meta_files {
        let unchanged = !force_full
            && stored_stats
                .get(&mf.rel_path)
                .is_some_and(|st| st.mtime_ns == mf.mtime_ns && st.size == mf.size);
        if unchanged {
            continue;
        }
        let Some(eid_str) = resolve_meta_file_entry_id(tx, kb, mf, stored_stats, warnings)? else {
            continue;
        };
        dirty_entry_ids.insert(eid_str.clone());
        let (kind, active_records) =
            crate::durable_claim_store::replace_entry_meta_and_durable_claim(
                tx, kb, mf, &eid_str, warnings,
            )?;
        if let Some(fname) = mf.abs_path.file_name().and_then(|n| n.to_str()) {
            parsed_by_fname.insert(fname.to_owned(), active_records);
        }
        upsert_file_stat(tx, kb, mf, kind, &eid_str)?;
    }
    Ok(parsed_by_fname)
}

fn resolve_meta_file_entry_id(
    tx: &Transaction<'_>,
    kb: &str,
    mf: &DiskFileStat,
    stored_stats: &BTreeMap<String, StoredFileStat>,
    warnings: &mut Vec<String>,
) -> Result<Option<String>, FesError> {
    let Some(fname) = mf.abs_path.file_name().and_then(|n| n.to_str()) else {
        warnings.push(format!(
            "{kb}:{}: skipped meta file with non-UTF-8 name",
            mf.rel_path
        ));
        upsert_file_stat(tx, kb, mf, "corrupt_meta", "")?;
        return Ok(None);
    };
    if let Some(stored_id) = stored_stats
        .get(&mf.rel_path)
        .map(|st| st.entry_id.as_str())
        .filter(|id| {
            !id.is_empty()
                && EntryId::parse_lenient(id).is_ok_and(|p| p.encoded_meta_filename() == fname)
        })
    {
        return Ok(Some(stored_id.to_owned()));
    }
    if EntryId::is_hashed_meta_filename(fname) {
        if let Some(matched) = resolve_hashed_meta_entry_id(tx, kb, fname)? {
            return Ok(Some(matched));
        }
    }
    match EntryId::from_encoded_meta_filename(fname) {
        Ok(eid) => Ok(Some(eid.as_str().to_owned())),
        Err(_) => {
            warnings.push(format!(
                "{kb}:{}: skipped meta file with invalid encoded entry id",
                mf.rel_path
            ));
            upsert_file_stat(tx, kb, mf, "corrupt_meta", "")?;
            Ok(None)
        }
    }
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
    pub(crate) racy_hash: String,
}

fn load_stored_file_stats(
    conn: &Connection,
    kb: &str,
) -> Result<BTreeMap<String, StoredFileStat>, FesError> {
    let mut stmt = conn
        .prepare("SELECT rel_path, kind, entry_id, mtime_ns, size, racy_hash FROM idx_file_stat WHERE kb = ?1")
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
                    racy_hash: r.get(5)?,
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

pub(crate) fn upsert_file_stat(
    tx: &Transaction<'_>,
    kb: &str,
    stat: &DiskFileStat,
    kind: &str,
    entry_id: &str,
) -> Result<(), FesError> {
    tx.execute(
        "INSERT OR REPLACE INTO idx_file_stat (kb, rel_path, kind, entry_id, mtime_ns, size, racy_hash)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![kb, stat.rel_path, kind, entry_id, stat.mtime_ns, stat.size, stat.racy_hash],
    )
    .map_err(sql_err)?;
    Ok(())
}
