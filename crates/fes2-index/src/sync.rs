use crate::fs_scan::{collect_markdown_files, collect_meta_files, DiskFileStat};
use crate::schema_sql::SqliteIndex;
use fes2_model::{
    EntryId, EpistemicRole, ErrorCode, FesError, FieldType, KbSchema, MetaKind, MetaRecord,
    VerificationStatus,
};
use fes2_patch::{
    compute_blake3_hex, evaluate_verification, parse_entry_lenient, parse_meta_jsonl, ParsedEntry,
};
use rusqlite::{params, Transaction};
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
        let schema_hash = compute_blake3_hex(src.schema_raw.as_bytes());
        let md_files = collect_markdown_files(src.root_dir)?;
        let meta_files = collect_meta_files(src.root_dir)?;

        let tx = self.conn.transaction().map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to begin sync tx: {err}"),
            )
        })?;

        let prev_schema_hash: Option<String> = tx
            .query_row(
                "SELECT schema_hash FROM idx_kb_state WHERE kb = ?1",
                params![src.kb_name],
                |r| r.get(0),
            )
            .ok();

        let force_full = prev_schema_hash.as_deref() != Some(schema_hash.as_str());
        if force_full {
            purge_kb_derived_rows(&tx, src.kb_name)?;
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

        // Check deleted stored files first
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
                    delete_entry_rows(&tx, src.kb_name, &st.entry_id)?;
                    stats.files_removed += 1;
                } else {
                    dirty_entry_ids.insert(st.entry_id.clone());
                }
            }
        }

        // Check changed/new meta files
        for mf in &meta_files {
            let unchanged = !force_full
                && stored_stats
                    .get(&mf.rel_path)
                    .is_some_and(|st| st.mtime_ns == mf.mtime_ns && st.size == mf.size);
            if !unchanged {
                if let Some(fname) = mf.abs_path.file_name().and_then(|n| n.to_str()) {
                    if let Ok(eid) = EntryId::from_encoded_meta_filename(fname) {
                        dirty_entry_ids.insert(eid.as_str().to_owned());
                        upsert_file_stat(&tx, src.kb_name, mf, "meta", eid.as_str())?;
                    }
                }
            }
        }

        // Index changed/new or meta-dirtied markdown entries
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
            if let Some(st) = cached {
                if !st.entry_id.is_empty() {
                    delete_entry_rows(&tx, src.kb_name, &st.entry_id)?;
                }
            }
            if let Some(indexed_id) = index_single_md_file(&tx, src, f)? {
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

fn sql_err(err: rusqlite::Error) -> FesError {
    FesError::new(ErrorCode::IndexError, format!("SQLite index error: {err}"))
}

fn purge_kb_derived_rows(tx: &Transaction<'_>, kb: &str) -> Result<(), FesError> {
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
        "DELETE FROM idx_link WHERE src_kb = ?1",
        "DELETE FROM idx_span WHERE kb = ?1",
    ] {
        tx.execute(sql, params![kb]).map_err(sql_err)?;
    }
    Ok(())
}

fn delete_entry_rows(tx: &Transaction<'_>, kb: &str, id: &str) -> Result<(), FesError> {
    let existing_rowid: Option<i64> = tx
        .query_row(
            "SELECT entry_rowid FROM idx_entry WHERE kb = ?1 AND id = ?2",
            params![kb, id],
            |r| r.get(0),
        )
        .ok();
    let Some(rid) = existing_rowid else {
        return Ok(());
    };
    tx.execute("DELETE FROM idx_fts WHERE rowid = ?1", params![rid])
        .map_err(sql_err)?;
    tx.execute("DELETE FROM idx_entry WHERE entry_rowid = ?1", params![rid])
        .map_err(sql_err)?;
    for sql in [
        "DELETE FROM idx_field_scalar WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_field_list WHERE kb = ?1 AND id = ?2",
        "DELETE FROM idx_link WHERE src_kb = ?1 AND src_id = ?2",
        "DELETE FROM idx_span WHERE kb = ?1 AND id = ?2",
    ] {
        tx.execute(sql, params![kb, id]).map_err(sql_err)?;
    }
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

fn fallback_id_from_rel_path(rel_path: &str) -> String {
    let stem = rel_path.strip_suffix(".md").unwrap_or(rel_path);
    let base = stem.rsplit('/').next().unwrap_or(stem);
    EntryId::slugify(base)
}

fn index_single_md_file(
    tx: &Transaction<'_>,
    src: &KbDiskSource<'_>,
    f: &DiskFileStat,
) -> Result<Option<String>, FesError> {
    let raw = std::fs::read_to_string(&f.abs_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", f.abs_path.display()),
        )
    })?;
    let fallback_id = fallback_id_from_rel_path(&f.rel_path);
    let Ok(parsed) = parse_entry_lenient(&raw, &fallback_id) else {
        return Ok(None);
    };
    let id_str = parsed
        .fields
        .get("id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&fallback_id);
    let eid =
        EntryId::parse_lenient(id_str).or_else(|_| EntryId::parse(&EntryId::slugify(id_str)))?;
    let title = parsed
        .fields
        .get("title")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(id_str);
    let entry_type = parsed
        .fields
        .get("type")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("note");
    let summary = parsed
        .fields
        .get("summary")
        .and_then(serde_json::Value::as_str);
    let direct_status = parsed
        .fields
        .get("status")
        .and_then(serde_json::Value::as_str);
    let content_hash = compute_blake3_hex(raw.as_bytes());
    let fields_json = serde_json::to_string(&parsed.fields).unwrap_or_else(|_| "{}".to_owned());

    let meta_records = read_entry_meta_records(src.root_dir, &eid)?;
    let (v_cnt, s_cnt, sw_cnt, corr_sw_cnt, ch_cnt) = tally_meta_signals(&parsed, &meta_records);

    delete_entry_rows(tx, src.kb_name, eid.as_str())?;
    tx.execute(
        "INSERT INTO idx_entry (
            kb, id, title, entry_type, rel_path, summary, content_hash,
            fm_start, fm_end, body_start, body_end, fields_json,
            direct_status, verified_anchors, stale_anchors, negative_sweeps, corroborating_sweeps, open_challenges
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            src.kb_name,
            eid.as_str(),
            title,
            entry_type,
            f.rel_path,
            summary,
            content_hash,
            i64::try_from(parsed.frontmatter_lines.0).unwrap_or(1),
            i64::try_from(parsed.frontmatter_lines.1).unwrap_or(1),
            i64::try_from(parsed.body_lines.0).unwrap_or(1),
            i64::try_from(parsed.body_lines.1).unwrap_or(1),
            fields_json,
            direct_status,
            v_cnt,
            s_cnt,
            sw_cnt,
            corr_sw_cnt,
            ch_cnt,
        ],
    )
    .map_err(sql_err)?;
    let entry_rowid = tx.last_insert_rowid();

    let tags_text = extract_list_strings(&parsed.fields, "tags").join(" ");
    tx.execute(
        "INSERT INTO idx_fts (rowid, kb, id, title, summary, tags_text, body_text) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![entry_rowid, src.kb_name, eid.as_str(), title, summary.unwrap_or(""), tags_text, parsed.body_str()],
    )
    .map_err(sql_err)?;

    index_facets_and_links(tx, src, eid.as_str(), entry_type, &parsed)?;
    Ok(Some(eid.as_str().to_owned()))
}

fn tally_meta_signals(doc: &ParsedEntry, records: &[MetaRecord]) -> (i64, i64, i64, i64, i64) {
    let mut verified = 0i64;
    let mut stale = 0i64;
    let mut sweeps = 0i64;
    let mut corr_sweeps = 0i64;
    let mut challenges = 0i64;
    for rec in records {
        match rec.kind {
            MetaKind::Verification => match evaluate_verification(doc, rec) {
                Some(VerificationStatus::Fresh) => verified += 1,
                Some(VerificationStatus::Stale { .. }) => stale += 1,
                None => {}
            },
            MetaKind::Sweep => {
                sweeps += 1;
                if let Some(v) = rec.verdict.as_deref() {
                    let lower = v.to_ascii_lowercase();
                    if matches!(lower.as_str(), "contradicts" | "falsifies" | "refutes")
                        && !rec.resolved
                    {
                        challenges += 1;
                    } else if matches!(
                        lower.as_str(),
                        "supports" | "corroborates" | "supports_absence"
                    ) {
                        corr_sweeps += 1;
                    }
                }
            }
            MetaKind::Challenge if !rec.resolved => challenges += 1,
            MetaKind::Challenge | MetaKind::WorkLog | MetaKind::Review | MetaKind::Comment => {}
        }
    }
    (verified, stale, sweeps, corr_sweeps, challenges)
}

fn index_facets_and_links(
    tx: &Transaction<'_>,
    src: &KbDiskSource<'_>,
    entry_id: &str,
    entry_type: &str,
    parsed: &ParsedEntry,
) -> Result<(), FesError> {
    let type_spec = src.schema.types.get(entry_type);
    for (field, val) in &parsed.fields {
        if matches!(field.as_str(), "id" | "title" | "summary") {
            continue;
        }
        match val {
            serde_json::Value::String(s) => {
                tx.execute(
                    "INSERT INTO idx_field_scalar (kb, id, field, val_text, val_num) VALUES (?1, ?2, ?3, ?4, NULL)",
                    params![src.kb_name, entry_id, field, s],
                )
                .map_err(sql_err)?;
            }
            serde_json::Value::Number(n) => {
                tx.execute(
                    "INSERT INTO idx_field_scalar (kb, id, field, val_text, val_num) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![src.kb_name, entry_id, field, n.to_string(), n.as_f64()],
                )
                .map_err(sql_err)?;
            }
            serde_json::Value::Bool(b) => {
                tx.execute(
                    "INSERT INTO idx_field_scalar (kb, id, field, val_text, val_num) VALUES (?1, ?2, ?3, ?4, NULL)",
                    params![src.kb_name, entry_id, field, b.to_string()],
                )
                .map_err(sql_err)?;
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    if let Some(s) = item.as_str() {
                        tx.execute(
                            "INSERT INTO idx_field_list (kb, id, field, item_text) VALUES (?1, ?2, ?3, ?4)",
                            params![src.kb_name, entry_id, field, s],
                        )
                        .map_err(sql_err)?;
                    }
                }
            }
            serde_json::Value::Null | serde_json::Value::Object(_) => {}
        }

        // Index ref / ref_list edges with epistemic role
        let is_ref_field = type_spec
            .and_then(|ts| ts.fields.get(field))
            .is_some_and(|fs| matches!(fs.field_type, FieldType::Ref | FieldType::RefList))
            || src.schema.relations.contains_key(field);
        if is_ref_field {
            let role_str = src
                .schema
                .relations
                .get(field)
                .and_then(|rel| rel.effective_epistemic_role(field))
                .map(epistemic_role_str);
            for target_raw in extract_ref_strings(val) {
                let (dst_kb, dst_id) = split_kb_id(src.kb_name, &target_raw);
                tx.execute(
                    "INSERT INTO idx_link (src_kb, src_id, relation, epistemic_role, dst_kb, dst_id, is_wikilink)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
                    params![src.kb_name, entry_id, field, role_str, dst_kb, dst_id],
                )
                .map_err(sql_err)?;
            }
        }
    }

    for wl in &parsed.wikilinks {
        let dst_kb = wl.kb.as_deref().unwrap_or(src.kb_name);
        tx.execute(
            "INSERT INTO idx_link (src_kb, src_id, relation, epistemic_role, dst_kb, dst_id, is_wikilink)
             VALUES (?1, ?2, 'wikilink', NULL, ?3, ?4, 1)",
            params![src.kb_name, entry_id, dst_kb, wl.target_id],
        )
        .map_err(sql_err)?;
    }

    for sp in parsed.span_infos() {
        tx.execute(
            "INSERT INTO idx_span (kb, id, kind, selector, start_line, end_line) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                src.kb_name,
                entry_id,
                sp.kind,
                sp.selector,
                i64::try_from(sp.start_line).unwrap_or(1),
                i64::try_from(sp.end_line).unwrap_or(1)
            ],
        )
        .map_err(sql_err)?;
    }
    Ok(())
}

fn epistemic_role_str(role: EpistemicRole) -> &'static str {
    match role {
        EpistemicRole::Supports => "supports",
        EpistemicRole::Contradicts => "contradicts",
        EpistemicRole::DependsOn => "depends_on",
        EpistemicRole::Supersedes => "supersedes",
    }
}

fn split_kb_id<'a>(default_kb: &'a str, raw: &'a str) -> (&'a str, &'a str) {
    if let Some((kb, id)) = raw.split_once(':') {
        (kb, id)
    } else {
        (default_kb, raw)
    }
}

fn extract_list_strings(fields: &BTreeMap<String, serde_json::Value>, key: &str) -> Vec<String> {
    fields
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn extract_ref_strings(val: &serde_json::Value) -> Vec<String> {
    match val {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn read_entry_meta_records(root_dir: &Path, eid: &EntryId) -> Result<Vec<MetaRecord>, FesError> {
    let meta_path = root_dir
        .join(".kb")
        .join("meta")
        .join(eid.encoded_meta_filename());
    if !meta_path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&meta_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading meta file '{}': {err}", meta_path.display()),
        )
    })?;
    parse_meta_jsonl(&raw)
}
