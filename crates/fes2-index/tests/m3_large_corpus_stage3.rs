use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{render_init_kb_yaml, ErrorCode, InitTemplate, KbSchema, QueryRequest, ReadScope};
use std::error::Error;
use std::sync::{Arc, Barrier};
use std::thread;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn build_date_fixture() -> Result<(TempDir, SqliteIndex), Box<dyn Error>> {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("dates_s3");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = render_init_kb_yaml("dates_s3", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    // Unquoted YAML integer date: 2024 (parsed as serde_json::Value::Number)
    std::fs::write(
        kb_dir.join("num_year.md"),
        "---\nid: num-2024\ntitle: Numeric Year\ntype: note\ndate: 2024\ntags: [alpha]\n---\nUnquoted year.\n",
    )?;
    std::fs::write(
        kb_dir.join("str_year.md"),
        "---\nid: str-2026\ntitle: String Year\ntype: note\ndate: \"2026\"\ntags: [beta]\n---\nCoarse year.\n",
    )?;
    std::fs::write(
        kb_dir.join("str_month.md"),
        "---\nid: str-2026-04\ntitle: String Month\ntype: note\ndate: \"2026-04\"\ntags: [gamma]\n---\nCoarse month.\n",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "dates_s3",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok((tmp, idx))
}

#[test]
fn unquoted_numeric_yaml_date_matches_since_and_until_bounds() -> TestResult {
    let (_tmp, idx) = build_date_fixture()?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["dates_s3"]);

    let mid_2024 = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            since: Some("2024-06-01".into()),
            until: Some("2024-12-31".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    let ids_mid: Vec<&str> = mid_2024.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids_mid, vec!["num-2024"]);

    let before_2024 = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            until: Some("2023-12-31".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(before_2024.total, 0);
    Ok(())
}

#[test]
fn invalid_dates_return_invalid_argument_and_inverted_ranges_return_zero() -> TestResult {
    let (_tmp, idx) = build_date_fixture()?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["dates_s3"]);

    for req in [
        QueryRequest {
            until: Some("not-a-date".into()),
            limit: 10,
            ..QueryRequest::default()
        },
        QueryRequest {
            until: Some("not-a-date".into()),
            group_by: Some("tags".into()),
            limit: 1,
            ..QueryRequest::default()
        },
        QueryRequest {
            since: Some("garbage-date".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    ] {
        let err = match planner.execute_query(&idx, "lib", &scope, &req) {
            Ok(out) => return Err(format!("expected InvalidArgument, got {out:?}").into()),
            Err(e) => e,
        };
        assert_eq!(err.code, ErrorCode::InvalidArgument);
    }

    // Inverted ranges MUST return 0 hits even against coarse year/month entries!
    let inverted_2026 = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            since: Some("2026-06-01".into()),
            until: Some("2026-04-01".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(inverted_2026.total, 0);

    let inverted_2024 = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            since: Some("2024-12-31".into()),
            until: Some("2024-01-01".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(inverted_2024.total, 0);
    Ok(())
}

#[test]
fn concurrent_init_conn_upgrade_and_stray_meta_regular_file_are_safe() -> TestResult {
    let tmp = TempDir::new()?;
    let db_path = tmp.path().join("concurrent_init.db");

    // Seed a legacy-ish DB with user_version = 0 and missing date_start_s column
    {
        let conn = rusqlite::Connection::open(&db_path)?;
        conn.execute_batch(
            "CREATE TABLE idx_entry (
                entry_rowid INTEGER PRIMARY KEY,
                kb TEXT NOT NULL, id TEXT NOT NULL, title TEXT NOT NULL,
                entry_type TEXT NOT NULL, rel_path TEXT NOT NULL, summary TEXT,
                content_hash TEXT NOT NULL, fm_start INTEGER NOT NULL,
                fm_end INTEGER NOT NULL, body_start INTEGER NOT NULL,
                body_end INTEGER NOT NULL, fields_json TEXT NOT NULL,
                direct_status TEXT, verified_anchors INTEGER NOT NULL,
                stale_anchors INTEGER NOT NULL, negative_sweeps INTEGER NOT NULL,
                corroborating_sweeps INTEGER NOT NULL, open_challenges INTEGER NOT NULL,
                UNIQUE (kb, id)
            );
            CREATE TABLE idx_file_stat (
                kb TEXT NOT NULL, rel_path TEXT NOT NULL, kind TEXT NOT NULL,
                entry_id TEXT NOT NULL, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL,
                PRIMARY KEY (kb, rel_path)
            );",
        )?;
    }

    let threads = 6usize;
    let barrier = Arc::new(Barrier::new(threads));
    let mut handles = Vec::with_capacity(threads);
    for _ in 0..threads {
        let p = db_path.clone();
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || -> Result<(), String> {
            b.wait();
            let idx = SqliteIndex::open(&p).map_err(|e| e.to_string())?;
            let ver: i64 = idx
                .connection()
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(|e| e.to_string())?;
            if ver != fes2_index::INDEX_SCHEMA_VERSION_BASE
                && ver != fes2_index::INDEX_SCHEMA_VERSION
            {
                return Err(format!("unexpected user_version {ver}"));
            }
            Ok(())
        }));
    }
    for h in handles {
        let res = h.join().map_err(|_| "worker thread panicked")?;
        res.map_err(std::io::Error::other)?;
    }

    // Stray regular file at `.kb/meta` must not break sync_kb
    let kb_dir = tmp.path().join("stray_meta");
    std::fs::create_dir_all(kb_dir.join(".kb"))?;
    std::fs::write(kb_dir.join(".kb").join("meta"), "not a directory")?;
    let kb_yaml = render_init_kb_yaml("stray", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    std::fs::write(
        kb_dir.join("ok.md"),
        "---\nid: ok-note\ntitle: OK\ntype: note\n---\nFine.\n",
    )?;

    let mut idx = SqliteIndex::open(&db_path)?;
    let stats = idx.sync_kb(&KbDiskSource {
        kb_name: "stray",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    assert_eq!(stats.files_indexed, 1);
    Ok(())
}
