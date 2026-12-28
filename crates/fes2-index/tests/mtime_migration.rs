#![allow(clippy::unwrap_used)]

use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{render_init_kb_yaml, InitTemplate, KbSchema, QueryRequest, ReadScope};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use rusqlite::Connection;
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

fn seed_legacy_db_without_mtime_ns(db_path: &std::path::Path) {
    let conn = Connection::open(db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE idx_kb_state (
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
        );",
    )
    .unwrap();

    conn.execute(
        "INSERT INTO idx_file_stat (kb, rel_path, kind, entry_id, mtime_ns, size)
         VALUES ('demo', 'notes/newer.md', 'md', 'newer', 1700000500000000000, 120),
                ('demo', 'notes/older.md', 'md', 'older', 1700000100000000000, 110)",
        [],
    )
    .unwrap();
    for (id, rel) in [
        ("newer", "notes/newer.md"),
        ("older", "notes/older.md"),
        ("orphan-stat", "notes/orphan-stat.md"),
    ] {
        conn.execute(
            "INSERT INTO idx_entry (
                kb, id, title, entry_type, rel_path, summary, content_hash,
                fm_start, fm_end, body_start, body_end, fields_json,
                direct_status, verified_anchors, stale_anchors,
                negative_sweeps, corroborating_sweeps, open_challenges
             ) VALUES (
                'demo', ?1, ?1, 'note', ?2, NULL, 'blake3:test',
                1, 4, 5, 8, '{}', NULL, 0, 0, 0, 0, 0
             )",
            rusqlite::params![id, rel],
        )
        .unwrap();
    }
}

#[test]
fn legacy_db_without_mtime_ns_column_upgrades_and_backfills_from_file_stat() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("legacy.db");
    seed_legacy_db_without_mtime_ns(&db_path);

    let idx = SqliteIndex::open(&db_path).unwrap();
    let conn = idx.connection();

    let mut stmt = conn.prepare("PRAGMA table_info(idx_entry)").unwrap();
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert!(cols.iter().any(|c| c == "mtime_ns"));

    let idx_exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'idx_entry_mtime'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    assert!(idx_exists);

    let newer_mtime: i64 = conn
        .query_row(
            "SELECT mtime_ns FROM idx_entry WHERE kb = 'demo' AND id = 'newer'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let older_mtime: i64 = conn
        .query_row(
            "SELECT mtime_ns FROM idx_entry WHERE kb = 'demo' AND id = 'older'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let fallback_mtime: i64 = conn
        .query_row(
            "SELECT mtime_ns FROM idx_entry WHERE kb = 'demo' AND id = 'orphan-stat'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(newer_mtime, 1_700_000_500_000_000_000);
    assert_eq!(older_mtime, 1_700_000_100_000_000_000);
    assert_eq!(fallback_mtime, 0);

    let scope = ReadScope::from_kbs(["demo"]);
    let desc_out = QueryPlanner::default()
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                sort: Some("-mtime".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    let desc_ids: Vec<&str> = desc_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(desc_ids, vec!["newer", "older", "orphan-stat"]);

    let asc_out = QueryPlanner::default()
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                sort: Some("mtime:asc".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    let asc_ids: Vec<&str> = asc_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(asc_ids, vec!["orphan-stat", "older", "newer"]);
}

#[test]
fn sort_mtime_breaks_ties_by_score_then_kb_and_id() {
    let tmp = TempDir::new().unwrap();
    let kb_a = tmp.path().join("kb-a");
    let kb_b = tmp.path().join("kb-b");
    std::fs::create_dir_all(&kb_a).unwrap();
    std::fs::create_dir_all(&kb_b).unwrap();

    let yaml_a = render_init_kb_yaml("kb-a", InitTemplate::Notes);
    let yaml_b = render_init_kb_yaml("kb-b", InitTemplate::Notes);
    std::fs::write(kb_a.join("kb.yaml"), &yaml_a).unwrap();
    std::fs::write(kb_b.join("kb.yaml"), &yaml_b).unwrap();
    let schema_a = KbSchema::parse_yaml(&yaml_a).unwrap();
    let schema_b = KbSchema::parse_yaml(&yaml_b).unwrap();

    let empty = BTreeMap::new();
    let entries = [
        (&kb_a, "zeta", "Zeta", "cobalt catalyst"),
        (&kb_a, "alpha", "Alpha", "cobalt cobalt cobalt catalyst"),
        (&kb_b, "beta", "Beta", "cobalt catalyst"),
    ];
    let shared_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    for (root, id, title, body) in entries {
        let p = root.join(format!("{id}.md"));
        std::fs::write(
            &p,
            create_entry_markdown(&NewEntrySpec {
                id,
                title,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body,
            }),
        )
        .unwrap();
        let f = std::fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(shared_time).unwrap();
    }

    let mut idx = SqliteIndex::open_in_memory().unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "kb-a",
        root_dir: &kb_a,
        schema: &schema_a,
        schema_raw: &yaml_a,
    })
    .unwrap();
    idx.sync_kb(&KbDiskSource {
        kb_name: "kb-b",
        root_dir: &kb_b,
        schema: &schema_b,
        schema_raw: &yaml_b,
    })
    .unwrap();

    let scope = ReadScope::from_kbs(["kb-a", "kb-b"]);
    let planner = QueryPlanner::default();

    // Structured tie-break (all equal mtime, no score): kb asc then id asc
    let plain_out = planner
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                sort: Some("-mtime".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    let plain_refs: Vec<&str> = plain_out
        .hits
        .iter()
        .map(|h| h.entry_ref.as_str())
        .collect();
    assert_eq!(plain_refs, vec!["kb-a:alpha", "kb-a:zeta", "kb-b:beta"]);

    // Lexical tie-break (all equal mtime): higher BM25 score first, then kb asc, id asc
    let lex_out = planner
        .execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some("cobalt".into()),
                sort: Some("mtime:asc".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )
        .unwrap();
    let lex_refs: Vec<&str> = lex_out.hits.iter().map(|h| h.entry_ref.as_str()).collect();
    assert_eq!(lex_refs[0], "kb-a:alpha");
    assert_eq!(lex_refs.len(), 3);
}
