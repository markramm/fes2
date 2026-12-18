use chrono::{TimeZone, Utc};
use fes2_index::{
    compute_epistemic_summary, list_entries_with_epistemic_by_types, summarize_kb_counts,
    KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, MetaKind, MetaRecord,
    QueryRequest, ReadScope,
};
use fes2_patch::{create_entry_markdown, encode_meta_jsonl_line, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn write_entry(
    root: &Path,
    rel: &str,
    (id, title, entry_type): (&str, &str, &str),
    tags: &[&str],
    fields: &BTreeMap<String, serde_json::Value>,
    body: &str,
) -> TestResult {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tag_vec: Vec<String> = tags.iter().map(|s| (*s).to_owned()).collect();
    std::fs::write(
        path,
        create_entry_markdown(&NewEntrySpec {
            id,
            title,
            entry_type,
            summary: None,
            tags: &tag_vec,
            fields,
            body,
        }),
    )?;
    Ok(())
}

fn make_meta(id: &str, day: u32, kind: MetaKind, note: &str) -> Result<MetaRecord, Box<dyn Error>> {
    let ts = Utc
        .with_ymd_and_hms(2026, 4, day, 12, 0, 0)
        .single()
        .ok_or("invalid timestamp")?;
    Ok(MetaRecord {
        id: id.to_owned(),
        ts,
        author: "tester".into(),
        kind,
        target: "entry".into(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.to_owned(),
    })
}

fn write_meta_records(kb_dir: &Path, entry_id: &str, records: &[MetaRecord]) -> TestResult {
    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let mut buf = String::new();
    for rec in records {
        buf.push_str(&encode_meta_jsonl_line(rec)?);
    }
    std::fs::write(meta_dir.join(format!("{entry_id}.jsonl")), buf)?;
    Ok(())
}

fn seed_legacy_v0_db(db_path: &Path) -> TestResult {
    let conn = rusqlite::Connection::open(db_path)?;
    conn.execute_batch(
        "PRAGMA user_version = 0;
         CREATE TABLE idx_kb_state (
             kb TEXT PRIMARY KEY,
             root_path TEXT NOT NULL,
             schema_hash TEXT NOT NULL
         );
         CREATE TABLE idx_file_stat (
             kb TEXT NOT NULL,
             rel_path TEXT NOT NULL,
             kind TEXT NOT NULL,
             entry_id TEXT NOT NULL,
             mtime_ns INTEGER NOT NULL,
             size INTEGER NOT NULL,
             PRIMARY KEY (kb, rel_path)
         );
         CREATE TABLE idx_entry (
             entry_rowid INTEGER PRIMARY KEY,
             kb TEXT NOT NULL,
             id TEXT NOT NULL,
             title TEXT NOT NULL,
             entry_type TEXT NOT NULL,
             rel_path TEXT NOT NULL,
             summary TEXT,
             content_hash TEXT NOT NULL,
             fm_start INTEGER NOT NULL,
             fm_end INTEGER NOT NULL,
             body_start INTEGER NOT NULL,
             body_end INTEGER NOT NULL,
             fields_json TEXT NOT NULL,
             direct_status TEXT,
             verified_anchors INTEGER NOT NULL,
             stale_anchors INTEGER NOT NULL,
             negative_sweeps INTEGER NOT NULL,
             corroborating_sweeps INTEGER NOT NULL,
             open_challenges INTEGER NOT NULL,
             UNIQUE (kb, id)
         );
         CREATE TABLE idx_lease (
             kb TEXT NOT NULL,
             id TEXT NOT NULL,
             worker_id TEXT NOT NULL,
             claimed_at TEXT NOT NULL,
             heartbeat_at TEXT NOT NULL,
             expires_at TEXT NOT NULL,
             PRIMARY KEY (kb, id)
         );
         CREATE TABLE idx_field_scalar (
             kb TEXT NOT NULL,
             id TEXT NOT NULL,
             field TEXT NOT NULL,
             val_text TEXT NOT NULL,
             val_num REAL,
             PRIMARY KEY (kb, id, field)
         );
         INSERT INTO idx_kb_state (kb, root_path, schema_hash)
         VALUES ('legacy', '/legacy', 'v2:oldhash');
         INSERT INTO idx_entry (
             entry_rowid, kb, id, title, entry_type, rel_path, summary, content_hash,
             fm_start, fm_end, body_start, body_end, fields_json, direct_status,
             verified_anchors, stale_anchors, negative_sweeps, corroborating_sweeps, open_challenges
         ) VALUES (
             1, 'legacy', 'alpha', 'Alpha Entry', 'note', 'alpha.md', NULL, 'blake3:old',
             1, 5, 6, 7, '{\"date\":\"2026-04-15\"}', NULL, 0, 0, 0, 0, 0
         );
         INSERT INTO idx_field_scalar (kb, id, field, val_text, val_num)
         VALUES ('legacy', 'alpha', 'date', '2026-04-15', NULL);",
    )?;
    Ok(())
}

#[test]
fn legacy_db_user_version_zero_upgrades_cleanly_on_read_and_sync() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("legacy_kb");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = render_init_kb_yaml("legacy", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let mut fields = BTreeMap::new();
    fields.insert("date".into(), json!("2026-04-15"));
    write_entry(
        &kb_dir,
        "alpha.md",
        ("alpha", "Alpha Entry", "note"),
        &["upgraded"],
        &fields,
        "Body for legacy upgrade test.",
    )?;
    let log_rec = make_meta("m-leg-1", 15, MetaKind::WorkLog, "Legacy meta log")?;
    write_meta_records(&kb_dir, "alpha", &[log_rec])?;

    let db_path = tmp.path().join("legacy_cache.db");
    seed_legacy_v0_db(&db_path)?;

    // Open upgrades schema and stamps user_version without failing.
    let mut idx = SqliteIndex::open(&db_path)?;
    let ver: i64 = idx
        .connection()
        .query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let expected_ver = if idx.has_rtree_support() {
        fes2_index::INDEX_SCHEMA_VERSION
    } else {
        fes2_index::INDEX_SCHEMA_VERSION_BASE
    };
    assert_eq!(ver, expected_ver);

    // Read BEFORE sync_kb works cleanly via newly added columns & idx_meta_record table.
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["legacy"]);
    let pre_sync = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            since: Some("2026-04-01".into()),
            until: Some("2026-04-30".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(pre_sync.total, 1);
    assert_eq!(pre_sync.hits[0].id, "alpha");
    assert!(idx
        .query_recent_meta_records(&["legacy".into()], None, 10)?
        .is_empty());

    // Running sync_kb upgrades v2 -> v3-meta1, populates date bounds and idx_meta_record.
    let src = KbDiskSource {
        kb_name: "legacy",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let st = idx.sync_kb(&src)?;
    assert_eq!(st.files_indexed, 1);
    assert_eq!(idx.write_tx_count(), 1);

    let (date_start, date_end): (Option<i64>, Option<i64>) = idx.connection().query_row(
        "SELECT date_start_s, date_end_excl_s FROM idx_entry WHERE kb = 'legacy' AND id = 'alpha'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(date_start.is_some() && date_end.is_some());

    let recent = idx.query_recent_meta_records(&["legacy".into()], None, 10)?;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].record.id, "m-leg-1");

    // Reopen exercises PRAGMA user_version fast-path; unchanged sync acquires 0 write transactions.
    let mut reopened = SqliteIndex::open(&db_path)?;
    let st2 = reopened.sync_kb(&src)?;
    assert_eq!(st2.files_indexed, 0);
    assert_eq!(reopened.write_tx_count(), 0);
    Ok(())
}

fn query_epistemic_ids(
    idx: &SqliteIndex,
    kb: &str,
    state: EpistemicState,
) -> Result<Vec<String>, Box<dyn Error>> {
    let out = QueryPlanner::default().execute_query(
        idx,
        "lib",
        &ReadScope::from_kbs([kb]),
        &QueryRequest {
            epistemic_filter: Some(state),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

#[test]
fn meta_only_incremental_sync_updates_idx_meta_record_and_epistemic_filters() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("meta_sync");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = render_init_kb_yaml("meta_sync", InitTemplate::Research);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let empty = BTreeMap::new();
    write_entry(
        &kb_dir,
        "claim-a.md",
        ("claim-a", "Claim A", "claim"),
        &["t"],
        &empty,
        "Claim A body text.",
    )?;
    write_entry(
        &kb_dir,
        "claim-b.md",
        ("claim-b", "Claim B", "claim"),
        &["t"],
        &empty,
        "Claim B body text.",
    )?;

    let md_meta_before = std::fs::metadata(kb_dir.join("claim-a.md"))?;
    let src = KbDiskSource {
        kb_name: "meta_sync",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&src)?;

    // 1. Add meta challenge while leaving claim-a.md untouched.
    let chal = make_meta("m-c1", 10, MetaKind::Challenge, "Open challenge on claim A")?;
    write_meta_records(&kb_dir, "claim-a", std::slice::from_ref(&chal))?;
    idx.sync_kb(&src)?;

    assert_eq!(
        query_epistemic_ids(&idx, "meta_sync", EpistemicState::Contested)?,
        vec!["claim-a"]
    );
    let meta_scope = ReadScope::from_kbs(["meta_sync"]);
    assert_eq!(
        compute_epistemic_summary(&idx, "meta_sync", "claim-a", &meta_scope)?.state,
        EpistemicState::Contested
    );
    assert_eq!(
        idx.query_recent_meta_records(&["meta_sync".into()], None, 10)?
            .len(),
        1
    );

    // 2. Append resolution record to meta file only -> contested clears, 2 meta records indexed.
    let mut resolve = make_meta("m-c2", 11, MetaKind::Challenge, "Resolved challenge")?;
    resolve.resolved = true;
    resolve.supersedes = Some("m-c1".into());
    write_meta_records(&kb_dir, "claim-a", &[chal, resolve])?;
    idx.sync_kb(&src)?;

    assert!(query_epistemic_ids(&idx, "meta_sync", EpistemicState::Contested)?.is_empty());
    assert_eq!(
        compute_epistemic_summary(&idx, "meta_sync", "claim-a", &meta_scope)?.state,
        EpistemicState::Unverified
    );
    assert_eq!(
        idx.query_recent_meta_records(&["meta_sync".into()], None, 10)?
            .len(),
        2
    );

    // 3. Modify meta to a corroborating sweep -> Supported via SQL epistemic pushdown.
    let mut sweep = make_meta("m-sw1", 12, MetaKind::Sweep, "Independent corroboration")?;
    sweep.verdict = Some("corroborates".into());
    write_meta_records(&kb_dir, "claim-a", &[sweep])?;
    idx.sync_kb(&src)?;

    assert_eq!(
        query_epistemic_ids(&idx, "meta_sync", EpistemicState::Supported)?,
        vec!["claim-a"]
    );

    // 4. Delete meta file while leaving claim-a.md untouched -> idx_meta_record & state clear.
    std::fs::remove_file(kb_dir.join(".kb").join("meta").join("claim-a.jsonl"))?;
    idx.sync_kb(&src)?;

    assert!(idx
        .query_recent_meta_records(&["meta_sync".into()], None, 10)?
        .is_empty());
    assert!(query_epistemic_ids(&idx, "meta_sync", EpistemicState::Supported)?.is_empty());
    assert_eq!(
        compute_epistemic_summary(&idx, "meta_sync", "claim-a", &meta_scope)?.state,
        EpistemicState::Unverified
    );

    let md_meta_after = std::fs::metadata(kb_dir.join("claim-a.md"))?;
    assert_eq!(md_meta_before.len(), md_meta_after.len());
    assert_eq!(md_meta_before.modified()?, md_meta_after.modified()?);

    let tx_before = idx.write_tx_count();
    idx.sync_kb(&src)?;
    assert_eq!(idx.write_tx_count(), tx_before);
    Ok(())
}

#[test]
fn repeated_reads_on_synced_kb_keep_write_tx_count_at_zero() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("ro");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = render_init_kb_yaml("ro", InitTemplate::Software);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let empty = BTreeMap::new();
    for i in 0..40usize {
        write_entry(
            &kb_dir,
            &format!("note-{i:02}.md"),
            (&format!("note-{i:02}"), &format!("Note {i:02}"), "note"),
            if i % 2 == 0 { &["even"] } else { &["odd"] },
            &empty,
            "Searchable cobalt catalyst body.",
        )?;
    }
    let rec = make_meta("m-ro-1", 10, MetaKind::WorkLog, "Synced log")?;
    write_meta_records(&kb_dir, "note-00", &[rec])?;

    let db_path = tmp.path().join("ro_cache.db");
    let src = KbDiskSource {
        kb_name: "ro",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    };
    {
        let mut init_idx = SqliteIndex::open(&db_path)?;
        init_idx.sync_kb(&src)?;
    }

    // Hold an external BEGIN IMMEDIATE writer lock while a fresh reader executes all read paths.
    let writer = rusqlite::Connection::open(&db_path)?;
    writer.execute_batch("BEGIN IMMEDIATE;")?;
    writer.execute(
        "INSERT OR REPLACE INTO idx_lease (kb_root_key, kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
         VALUES ('lock-root', 'ro', 'note-00', 'w1', NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
        [],
    )?;

    let mut reader = SqliteIndex::open(&db_path)?;
    reader
        .connection()
        .execute_batch("PRAGMA busy_timeout = 0;")?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["ro"]);

    for _ in 0..3 {
        let st = reader.sync_kb(&src)?;
        assert_eq!(st.files_indexed, 0);
        let list_out = planner.execute_query(
            &reader,
            "lib",
            &scope,
            &QueryRequest {
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(list_out.total, 40);

        let facets_out = planner.execute_query(
            &reader,
            "lib",
            &scope,
            &QueryRequest {
                group_by: Some("tags".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(facets_out.facets.get("tags").map(Vec::len), Some(2));

        let search_out = planner.execute_query(
            &reader,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("cobalt catalyst".into()),
                tag: Some("even".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(search_out.total, 20);

        let counts = summarize_kb_counts(&reader, "ro", &scope)?;
        assert_eq!(counts.total_entries, 40);

        let qrows = list_entries_with_epistemic_by_types(&reader, "ro", &["note".into()], &scope)?;
        assert_eq!(qrows.len(), 40);

        let pulse = reader.query_recent_meta_records(&["ro".into()], None, 5)?;
        assert_eq!(pulse.len(), 1);
    }

    assert_eq!(reader.write_tx_count(), 0);
    writer.execute_batch("ROLLBACK;")?;
    Ok(())
}
