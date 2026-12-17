use chrono::{TimeZone, Utc};
use fes2_index::{
    compute_epistemic_summary, summarize_kb_counts, KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, MetaKind, MetaRecord,
    QueryRequest, ReadScope, WhereClause, WhereOperator,
};
use fes2_patch::{create_entry_markdown, encode_meta_jsonl_line, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use std::time::Instant;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn write_md(root: &Path, rel: &str, spec: &NewEntrySpec<'_>) -> TestResult {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, create_entry_markdown(spec))?;
    Ok(())
}

fn write_note(
    root: &Path,
    rel: &str,
    (id, title, entry_type): (&str, &str, &str),
    tags: &[&str],
    fields: &BTreeMap<String, serde_json::Value>,
    body: &str,
) -> TestResult {
    let tag_vec: Vec<String> = tags.iter().map(|s| (*s).to_owned()).collect();
    write_md(
        root,
        rel,
        &NewEntrySpec {
            id,
            title,
            entry_type,
            summary: None,
            tags: &tag_vec,
            fields,
            body,
        },
    )
}

#[test]
fn unchanged_sync_acquires_zero_begin_immediate_locks_even_under_active_writer() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_root = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_root)?;
    let kb_yaml = render_init_kb_yaml("notes", InitTemplate::Notes);
    std::fs::write(kb_root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let empty = BTreeMap::new();
    write_note(
        &kb_root,
        "alpha.md",
        ("alpha", "Alpha", "note"),
        &["t1"],
        &empty,
        "Body alpha.",
    )?;

    let db_path = tmp.path().join("cache.db");
    let src = KbDiskSource {
        kb_name: "notes",
        root_dir: &kb_root,
        schema: &schema,
        schema_raw: &kb_yaml,
    };

    let mut idx = SqliteIndex::open(&db_path)?;
    let st1 = idx.sync_kb(&src)?;
    assert_eq!(st1.files_indexed, 1);
    assert_eq!(idx.write_tx_count(), 1);

    // Repeated unchanged sync takes ZERO BEGIN IMMEDIATE transactions.
    let st2 = idx.sync_kb(&src)?;
    assert_eq!(st2.files_indexed, 0);
    assert_eq!(st2.files_removed, 0);
    assert_eq!(idx.write_tx_count(), 1);

    // Hold an active exclusive BEGIN IMMEDIATE writer lock on a second connection, open a fresh
    // reader handle with busy_timeout=0, and confirm unchanged sync_kb succeeds without locking.
    let writer_conn = rusqlite::Connection::open(&db_path)?;
    writer_conn.execute_batch("BEGIN IMMEDIATE;")?;
    writer_conn.execute(
        "INSERT OR REPLACE INTO idx_lease (kb_root_key, kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
         VALUES ('lock-root', 'notes', 'alpha', 'w1', NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
        [],
    )?;

    let mut reader = SqliteIndex::open(&db_path)?;
    reader
        .connection()
        .execute_batch("PRAGMA busy_timeout = 0;")?;
    let st_concurrent = reader.sync_kb(&src)?;
    assert_eq!(st_concurrent.files_indexed, 0);
    assert_eq!(st_concurrent.files_removed, 0);
    assert_eq!(reader.write_tx_count(), 0);

    writer_conn.execute_batch("ROLLBACK;")?;
    drop(writer_conn);

    // Once a file changes on disk, sync_kb opens exactly one write transaction.
    write_note(
        &kb_root,
        "beta.md",
        ("beta", "Beta", "note"),
        &["t2"],
        &empty,
        "Body beta.",
    )?;
    let st3 = reader.sync_kb(&src)?;
    assert_eq!(st3.files_indexed, 1);
    assert_eq!(reader.write_tx_count(), 1);
    Ok(())
}

fn seed_pushdown_fixture(root: &Path) -> Result<SqliteIndex, Box<dyn Error>> {
    let kb1 = root.join("kb1");
    let kb2 = root.join("kb2");
    let kb3 = root.join("kb3");
    for (dir, name) in [(&kb1, "kb1"), (&kb2, "kb2"), (&kb3, "kb3")] {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            dir.join("kb.yaml"),
            render_init_kb_yaml(name, InitTemplate::Notes),
        )?;
    }

    let mut f_dated = BTreeMap::new();
    f_dated.insert("date".into(), json!("2024-06-15"));
    f_dated.insert("score_num".into(), json!(42));
    write_note(
        &kb1,
        "item_01.md",
        ("foo_bar", "Charlie", "note"),
        &["rate_100%", "foo_bar", "alpha"],
        &f_dated,
        "Dated entry.",
    )?;

    let mut f_empty = BTreeMap::new();
    f_empty.insert("date".into(), json!(""));
    f_empty.insert("score_num".into(), json!(10));
    write_note(
        &kb1,
        "item_02.md",
        ("fooxbar", "Alpha", "note"),
        &["ratex100abc", "fooxbar"],
        &f_empty,
        "Empty date.",
    )?;

    let mut f_blank = BTreeMap::new();
    f_blank.insert("date".into(), json!("   "));
    write_note(
        &kb1,
        "item_03.md",
        ("blank_date", "Bravo", "note"),
        &["alpha"],
        &f_blank,
        "Blank date.",
    )?;

    let empty = BTreeMap::new();
    write_note(
        &kb1,
        "item_04.md",
        ("undated_note", "Delta", "note"),
        &["alpha"],
        &empty,
        "No date.",
    )?;

    let mut f_old = BTreeMap::new();
    f_old.insert("date".into(), json!("2023-01-10"));
    f_old.insert("score_num".into(), json!(99));
    write_note(
        &kb2,
        "item_05.md",
        ("early_note", "Echo", "note"),
        &["alpha"],
        &f_old,
        "Earlier in kb2.",
    )?;

    write_note(
        &kb3,
        "hidden.md",
        ("foo_bar_hidden", "Zeta", "note"),
        &["rate_100%", "foo_bar", "alpha"],
        &f_dated,
        "Hidden KB.",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    for (dir, name) in [(&kb1, "kb1"), (&kb2, "kb2"), (&kb3, "kb3")] {
        let raw = std::fs::read_to_string(dir.join("kb.yaml"))?;
        let schema = KbSchema::parse_yaml(&raw)?;
        idx.sync_kb(&KbDiskSource {
            kb_name: name,
            root_dir: dir,
            schema: &schema,
            schema_raw: &raw,
        })?;
    }
    Ok(idx)
}

#[test]
fn sql_pushdown_enforces_like_escaping_until_undated_exclusion_and_sort_before_limit() -> TestResult
{
    let tmp = TempDir::new()?;
    let idx = seed_pushdown_fixture(tmp.path())?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["kb1", "kb2", "kb3"]);

    // 1. --until explicitly excludes undated, empty-date, and whitespace-date rows.
    let until_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            kbs: vec!["kb1".into(), "kb2".into()],
            until: Some("2099-12-31".into()),
            limit: 25,
            ..QueryRequest::default()
        },
    )?;
    let until_ids: Vec<&str> = until_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(until_ids, vec!["foo_bar", "early_note"]);

    // 2. LIKE wildcard escaping for `%` and `_` in rescue_tag_and_id_matches, scoped to kb1+kb2.
    let pct_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            kbs: vec!["kb1".into(), "kb2".into()],
            text: Some("rate_100%".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(pct_out.tag_matches, vec!["rate_100%"]);

    let underscore_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            kbs: vec!["kb1".into(), "kb2".into()],
            text: Some("foo_bar".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(underscore_out.tag_matches, vec!["foo_bar"]);
    assert_eq!(underscore_out.identifier_matches, vec!["kb1:foo_bar"]);

    // 3. --where numeric comparison + --tag pushdown across multi-KB subset (excludes kb3).
    let where_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            kbs: vec!["kb1".into(), "kb2".into()],
            tag: Some("alpha".into()),
            where_clauses: vec![WhereClause {
                target: "score_num".into(),
                op: WhereOperator::Gte,
                value: "42".into(),
            }],
            limit: 25,
            ..QueryRequest::default()
        },
    )?;
    let where_refs: Vec<&str> = where_out
        .hits
        .iter()
        .map(|h| h.entry_ref.as_str())
        .collect();
    assert_eq!(where_refs, vec!["kb1:foo_bar", "kb2:early_note"]);

    // 4. Sort BEFORE LIMIT/OFFSET on title ascending across kb1+kb2.
    let paged = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            kbs: vec!["kb1".into(), "kb2".into()],
            sort: Some("title:asc".into()),
            offset: 1,
            limit: 2,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(paged.total, 5);
    let titles: Vec<&str> = paged.hits.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(titles, vec!["Bravo", "Charlie"]);
    Ok(())
}

fn write_challenge_meta(kb_dir: &Path, id: &str) -> TestResult {
    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let ts = Utc
        .with_ymd_and_hms(2025, 5, 1, 12, 0, 0)
        .single()
        .ok_or("invalid timestamp")?;
    let challenge = MetaRecord {
        id: "m-chal-1".into(),
        ts,
        author: "reviewer".into(),
        kind: MetaKind::Challenge,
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
        note: "Needs counter-check".into(),
    };
    std::fs::write(
        meta_dir.join(format!("{id}.jsonl")),
        encode_meta_jsonl_line(&challenge)?,
    )?;
    Ok(())
}

fn write_corroboration_meta(kb_dir: &Path, id: &str) -> TestResult {
    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let sweep = MetaRecord {
        id: "m-sw-1".into(),
        ts: chrono::DateTime::parse_from_rfc3339("2026-04-02T00:00:00Z")?
            .with_timezone(&chrono::Utc),
        author: "tester".into(),
        kind: MetaKind::Sweep,
        target: "entry".into(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: Some("corroborates".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Corroborating sweep".into(),
    };
    std::fs::write(
        meta_dir.join(format!("{id}.jsonl")),
        encode_meta_jsonl_line(&sweep)?,
    )?;
    Ok(())
}

fn seed_epistemic_large_kb(kb_dir: &Path) -> Result<SqliteIndex, Box<dyn Error>> {
    std::fs::create_dir_all(kb_dir)?;
    let kb_yaml = render_init_kb_yaml("large", InitTemplate::Research);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let cases: [(&str, &str, &str, BTreeMap<String, serde_json::Value>); 7] = [
        (
            "e_refuted.md",
            "e-refuted",
            "Refuted premise",
            BTreeMap::from([("status".into(), json!("refuted"))]),
        ),
        (
            "e_comp_1.md",
            "e-comp-1",
            "Compromised hop 1",
            BTreeMap::from([("depends_on".into(), json!(["e-refuted"]))]),
        ),
        (
            "e_comp_2.md",
            "e-comp-2",
            "Compromised hop 2",
            BTreeMap::from([("depends_on".into(), json!(["e-comp-1"]))]),
        ),
        (
            "e_cyc_a.md",
            "e-cyc-a",
            "Cycle A",
            BTreeMap::from([("depends_on".into(), json!(["e-cyc-b"]))]),
        ),
        (
            "e_cyc_b.md",
            "e-cyc-b",
            "Cycle B",
            BTreeMap::from([("depends_on".into(), json!(["e-cyc-a"]))]),
        ),
        (
            "e_supported.md",
            "e-supported",
            "Supported claim",
            BTreeMap::from([("status".into(), json!("supported"))]),
        ),
        (
            "e_contested.md",
            "e-contested",
            "Contested claim",
            BTreeMap::new(),
        ),
    ];
    for (rel, id, title, fields) in &cases {
        write_note(
            kb_dir,
            rel,
            (id, title, "claim"),
            &["special"],
            fields,
            title,
        )?;
    }
    write_challenge_meta(kb_dir, "e-contested")?;
    write_corroboration_meta(kb_dir, "e-supported")?;

    for i in 0..1000usize {
        let mut f = BTreeMap::new();
        f.insert(
            "date".into(),
            json!(format!("2024-{:02}-{:02}", (i % 12) + 1, (i % 28) + 1)),
        );
        let tag = if i % 50 == 0 { "hot" } else { "bulk" };
        write_note(
            kb_dir,
            &format!("bulk/note-{i:04}.md"),
            (
                &format!("note-{i:04}"),
                &format!("Bulk Note {i:04}"),
                "observation",
            ),
            &[tag],
            &f,
            "Standard bulk observation body.",
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "large",
        root_dir: kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok(idx)
}

#[test]
fn epistemic_cte_pushdown_matches_per_entry_evaluation_and_scales_on_large_corpus() -> TestResult {
    let tmp = TempDir::new()?;
    let idx = seed_epistemic_large_kb(&tmp.path().join("large"))?;

    let scope = ReadScope::from_kbs(["large"]);
    let t0 = Instant::now();
    let counts = summarize_kb_counts(&idx, "large", &scope)?;
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(counts.total_entries, 1007);
    assert_eq!(counts.epistemic_counts.get("refuted").copied(), Some(1));
    assert_eq!(counts.epistemic_counts.get("contested").copied(), Some(1));
    assert_eq!(counts.epistemic_counts.get("compromised").copied(), Some(2));
    assert_eq!(counts.epistemic_counts.get("supported").copied(), Some(1));
    assert_eq!(
        counts.epistemic_counts.get("unverified").copied(),
        Some(1002)
    );
    assert!(
        elapsed_ms < 500,
        "summarize_kb_counts on 1007 entries took {elapsed_ms}ms"
    );

    for (id, expected) in [
        ("e-refuted", EpistemicState::Refuted),
        ("e-comp-1", EpistemicState::Compromised),
        ("e-comp-2", EpistemicState::Compromised),
        ("e-cyc-a", EpistemicState::Unverified),
        ("e-cyc-b", EpistemicState::Unverified),
        ("e-supported", EpistemicState::Supported),
        ("e-contested", EpistemicState::Contested),
    ] {
        assert_eq!(
            compute_epistemic_summary(&idx, "large", id, &scope)?.state,
            expected,
            "mismatch for {id}"
        );
    }

    let planner = QueryPlanner::default();
    let comp_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            epistemic_filter: Some(EpistemicState::Compromised),
            limit: 25,
            ..QueryRequest::default()
        },
    )?;
    let comp_ids: Vec<&str> = comp_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(comp_ids, vec!["e-comp-1", "e-comp-2"]);

    let hot_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            tag: Some("hot".into()),
            since: Some("2024-06-01".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert!(hot_out.total > 0 && hot_out.total <= 20);
    Ok(())
}

#[test]
fn sync_warnings_attach_kb_relative_file_paths() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("warn_kb");
    std::fs::create_dir_all(kb_dir.join("nested"))?;
    std::fs::create_dir_all(kb_dir.join(".kb").join("meta"))?;
    let kb_yaml = render_init_kb_yaml("warn_kb", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    std::fs::write(
        kb_dir.join("nested").join("broken.md"),
        "---\nid: [unclosed yaml\n---\nbody\n",
    )?;
    std::fs::write(
        kb_dir.join(".kb").join("meta").join("alpha.jsonl"),
        "{not valid json}\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let st = idx.sync_kb(&KbDiskSource {
        kb_name: "warn_kb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    assert!(
        st.warnings
            .iter()
            .any(|w| w.contains("warn_kb:nested/broken.md")),
        "expected nested/broken.md warning, got: {:?}",
        st.warnings
    );
    assert!(
        st.warnings
            .iter()
            .any(|w| w.contains("warn_kb:.kb/meta/alpha.jsonl")),
        "expected .kb/meta/alpha.jsonl warning, got: {:?}",
        st.warnings
    );
    Ok(())
}
