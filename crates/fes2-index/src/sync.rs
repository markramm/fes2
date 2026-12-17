use crate::fs_scan::{collect_markdown_files, collect_meta_files, DiskFileStat};
use crate::protocol_store::purge_kb_protocol_rows;
use crate::schema_sql::SqliteIndex;
use crate::sync_entry::{delete_entry_rows, index_single_md_file, sql_err};
use fes2_model::{EntryId, ErrorCode, FesError, KbSchema};
use fes2_patch::{compute_blake3_hex, parse_meta_jsonl};
use rusqlite::{params, Transaction, TransactionBehavior};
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
}

impl SqliteIndex {
    /// Incrementally synchronizes SQLite derived tables against disk `.md` and `.kb/meta/*.jsonl` files.
    pub fn sync_kb(&mut self, src: &KbDiskSource<'_>) -> Result<KbSyncStats, FesError> {
        let has_rtree = self.has_rtree_support();
        let schema_hash = format!("v2-fts3:{}", compute_blake3_hex(src.schema_raw.as_bytes()));
        let md_files = collect_markdown_files(src.root_dir, src.schema)?;
        let meta_files = collect_meta_files(src.root_dir)?;
        let pre_registered_kbs = self.known_library_kbs.clone();

        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to begin sync tx: {err}"),
                )
            })?;

        let known_kbs = collect_known_kbs(&tx, &pre_registered_kbs, src.kb_name)?;

        let prev_schema_hash: Option<String> = tx
            .query_row(
                "SELECT schema_hash FROM idx_kb_state WHERE kb = ?1",
                params![src.kb_name],
                |r| r.get(0),
            )
            .ok();

        let force_full = prev_schema_hash.as_deref() != Some(schema_hash.as_str());
        if force_full {
            purge_kb_derived_rows(&tx, src.kb_name, has_rtree)?;
            sync_relation_meta(&tx, src.kb_name, src.schema)?;
            tx.execute(
                "INSERT OR REPLACE INTO idx_kb_state (kb, root_path, schema_hash) VALUES (?1, ?2, ?3)",
                params![src.kb_name, src.root_dir.to_string_lossy().as_ref(), schema_hash],
            )
            .map_err(sql_err)?;
        }

        let stored_stats = load_stored_file_stats(&tx, src.kb_name)?;
        let mut stats = KbSyncStats::default();
        let mut dirty_entry_ids = BTreeSet::new();
        let mut current_rel_paths = BTreeSet::new();

        for f in &md_files {
            current_rel_paths.insert(f.rel_path.clone());
        }
        for mf in &meta_files {
            current_rel_paths.insert(mf.rel_path.clone());
        }
        for (old_rel, st) in &stored_stats {
            if !current_rel_paths.contains(old_rel) {
                tx.execute(
                    "DELETE FROM idx_file_stat WHERE kb = ?1 AND rel_path = ?2",
                    params![src.kb_name, old_rel],
                )
                .map_err(sql_err)?;
                if st.kind == "md" {
                    if !st.entry_id.is_empty() {
                        delete_entry_rows(&tx, src.kb_name, &st.entry_id, has_rtree)?;
                        dirty_entry_ids.insert(st.entry_id.clone());
                    }
                    stats.files_removed += 1;
                } else {
                    dirty_entry_ids.insert(st.entry_id.clone());
                }
            }
        }

        sync_meta_files(
            &tx,
            src.kb_name,
            force_full,
            &meta_files,
            &stored_stats,
            &mut dirty_entry_ids,
        )?;

        for f in &md_files {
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
            let already_deleted_id = match cached {
                Some(st) if !st.entry_id.is_empty() => {
                    delete_entry_rows(&tx, src.kb_name, &st.entry_id, has_rtree)?;
                    Some(st.entry_id.as_str())
                }
                _ => None,
            };
            if let Some(indexed_id) =
                index_single_md_file(&tx, src, f, already_deleted_id, has_rtree, &known_kbs)?
            {
                upsert_file_stat(&tx, src.kb_name, f, "md", &indexed_id)?;
                stats.files_indexed += 1;
            } else {
                upsert_file_stat(&tx, src.kb_name, f, "corrupt", "")?;
            }
        }

        tx.commit().map_err(sql_err)?;
        Ok(stats)
    }
}

fn collect_known_kbs(
    tx: &Transaction<'_>,
    pre_registered: &BTreeSet<String>,
    current_kb: &str,
) -> Result<Vec<String>, FesError> {
    let mut kbs: BTreeSet<String> = pre_registered.clone();
    kbs.insert(current_kb.to_owned());
    let mut stmt = tx.prepare("SELECT kb FROM idx_kb_state").map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(sql_err)?;
    for row in rows {
        kbs.insert(row.map_err(sql_err)?);
    }
    Ok(kbs.into_iter().collect())
}

fn sync_meta_files(
    tx: &Transaction<'_>,
    kb: &str,
    force_full: bool,
    meta_files: &[DiskFileStat],
    stored_stats: &BTreeMap<String, StoredFileStat>,
    dirty_entry_ids: &mut BTreeSet<String>,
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
            continue;
        };
        let Ok(eid) = EntryId::from_encoded_meta_filename(fname) else {
            continue;
        };
        dirty_entry_ids.insert(eid.as_str().to_owned());
        let is_valid = std::fs::read_to_string(&mf.abs_path)
            .ok()
            .is_some_and(|raw| parse_meta_jsonl(&raw).is_ok());
        let kind = if is_valid { "meta" } else { "corrupt_meta" };
        upsert_file_stat(tx, kb, mf, kind, eid.as_str())?;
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
    ] {
        tx.execute(sql, params![kb]).map_err(sql_err)?;
    }
    purge_kb_protocol_rows(tx, kb, has_rtree)?;
    Ok(())
}

struct StoredFileStat {
    kind: String,
    entry_id: String,
    mtime_ns: i64,
    size: i64,
}

fn load_stored_file_stats(
    tx: &Transaction<'_>,
    kb: &str,
) -> Result<BTreeMap<String, StoredFileStat>, FesError> {
    let mut stmt = tx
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
