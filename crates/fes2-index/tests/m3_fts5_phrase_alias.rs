use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, InitTemplate, KbSchema, MatchVerdict, QueryRequest, ReadScope,
};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn fts5_exact_phrase_prefix_and_hostile_punctuation_handling() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("searchkb", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let empty = BTreeMap::new();

    for (id, title, body) in [
        (
            "doc-contiguous",
            "Bond Underwriting",
            "Automated municipal conduit bond underwriting report for county.",
        ),
        (
            "doc-scattered",
            "Scattered Words",
            "Automated review of underwriting and municipal report for bond conduit.",
        ),
        (
            "doc-prefix",
            "Security Audit",
            "Surveillance camera audit with cryptographic verification and 287(g) reference.",
        ),
    ] {
        std::fs::write(
            root.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body,
            }),
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "searchkb",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;

    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["searchkb"]);
    let run = |text: &str| {
        planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some(text.into()),
                ..QueryRequest::default()
            },
        )
    };

    // Contiguous exact phrase hits only doc-contiguous, never doc-scattered.
    let exact = run("\"municipal conduit bond\"")?;
    assert_eq!(exact.match_verdict, MatchVerdict::Strong);
    assert_eq!(exact.total, 1);
    assert_eq!(exact.hits[0].id, "doc-contiguous");

    // Non-contiguous phrase never relaxes to unordered OR.
    let non_contig = run("\"automated report\"")?;
    assert_eq!(non_contig.match_verdict, MatchVerdict::None);
    assert_eq!(non_contig.total, 0);

    // Prefix terms match FTS5 prefixes.
    let pref = run("surveill*")?;
    assert_eq!(pref.match_verdict, MatchVerdict::Strong);
    assert_eq!(pref.total, 1);
    assert_eq!(pref.hits[0].id, "doc-prefix");

    let pref_crypto = run("cryptograph*")?;
    assert_eq!(pref_crypto.total, 1);
    assert_eq!(pref_crypto.hits[0].id, "doc-prefix");

    // Combined phrase + prefix boolean query.
    let combo = run("(\"municipal conduit bond\" OR surveill*)")?;
    assert_eq!(combo.match_verdict, MatchVerdict::Strong);
    let combo_ids: Vec<&str> = combo.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(combo_ids.len(), 2);
    assert!(combo_ids.contains(&"doc-contiguous"));
    assert!(combo_ids.contains(&"doc-prefix"));

    // Phrase prefix and inner escaped quotes.
    let phrase_pref = run("\"municipal cond\"*")?;
    assert_eq!(phrase_pref.total, 1);
    assert_eq!(phrase_pref.hits[0].id, "doc-contiguous");

    let escaped_inner = run("\"municipal \\\"conduit\\\" bond\"")?;
    assert_eq!(escaped_inner.total, 1);
    assert_eq!(escaped_inner.hits[0].id, "doc-contiguous");

    assert_hostile_fts5_queries_never_crash(&idx, &scope)?;
    Ok(())
}

fn assert_hostile_fts5_queries_never_crash(idx: &SqliteIndex, scope: &ReadScope) -> TestResult {
    let planner = QueryPlanner::default();
    let run = |text: &str| {
        planner.execute_query(
            idx,
            "lib",
            scope,
            &QueryRequest {
                text: Some(text.into()),
                ..QueryRequest::default()
            },
        )
    };
    for hostile in [
        "\"",
        "\"\"",
        "\"\"\"",
        "\"unbalanced",
        "\"unclosed phrase",
        "foo\"",
        "foo\"bar\"baz",
        "\"a\"\"b\"",
        "foo\"bar\"*",
        "\"foo\\\"",
        "municipal \"unclosed conduit",
        "*",
        "**",
        "***",
        "---*",
        "\"\"*",
        "foo-*",
        "287(g)*",
        "()",
        "(())",
        "(((",
        ")))",
        "(\"municipal\" OR )",
        "AND",
        "OR",
        "NOT",
        "AND OR NOT",
        "title:secret",
        "title:municipal",
        "nonexistent_col:municipal",
        "NEAR(municipal bond)",
        "^municipal",
        "municipal + bond - audit",
        "(\"unclosed",
        "\"municipal\" )",
    ] {
        let out = run(hostile)?;
        assert!(out.total <= 3, "hostile query {hostile:?} failed cleanly");
    }
    // Column-filter injection syntax is quoted as a literal term, never executed as an FTS5 column filter.
    assert_eq!(run("title:secret")?.total, 0);
    assert_eq!(run("nonexistent_col:municipal")?.total, 0);
    let unclosed_hit = run("municipal \"unclosed conduit")?;
    assert!(unclosed_hit.total >= 1);
    Ok(())
}

#[test]
fn fts5_unicode_exact_phrases_and_prefixes() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("unikb", InitTemplate::Notes);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;
    let empty = BTreeMap::new();

    for (id, title, body) in [
        (
            "uni-contig",
            "Café Résumé Notes",
            "Detailed café résumé for Überwachung audit and 東京 会議 minutes.",
        ),
        (
            "uni-scattered",
            "Scattered Unicode",
            "Separate résumé notes far from café, plus 会議 summary about 東京.",
        ),
    ] {
        std::fs::write(
            root.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id,
                title,
                entry_type: "note",
                summary: None,
                tags: &[],
                fields: &empty,
                body,
            }),
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "unikb",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;

    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["unikb"]);
    let run = |text: &str| {
        planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some(text.into()),
                ..QueryRequest::default()
            },
        )
    };

    let latin_phrase = run("\"café résumé\"")?;
    assert_eq!(latin_phrase.match_verdict, MatchVerdict::Strong);
    assert_eq!(latin_phrase.total, 1);
    assert_eq!(latin_phrase.hits[0].id, "uni-contig");

    let cjk_phrase = run("\"東京 会議\"")?;
    assert_eq!(cjk_phrase.match_verdict, MatchVerdict::Strong);
    assert_eq!(cjk_phrase.total, 1);
    assert_eq!(cjk_phrase.hits[0].id, "uni-contig");

    let non_contig_uni = run("\"café audit\"")?;
    assert_eq!(non_contig_uni.match_verdict, MatchVerdict::None);
    assert_eq!(non_contig_uni.total, 0);

    let umlaut_pref = run("überw*")?;
    assert_eq!(umlaut_pref.match_verdict, MatchVerdict::Strong);
    assert_eq!(umlaut_pref.total, 1);
    assert_eq!(umlaut_pref.hits[0].id, "uni-contig");

    let cjk_pref = run("東京*")?;
    assert_eq!(cjk_pref.match_verdict, MatchVerdict::Strong);
    assert_eq!(cjk_pref.total, 2);

    // Hostile Unicode quotes/prefixes never crash.
    for hostile in ["\"café", "résumé\"", "\"東京\"*", "über*\"café"] {
        let _ = run(hostile)?;
    }
    Ok(())
}

#[test]
fn fts5_indexes_aliases_identifiable_values_and_upgrades_legacy_schema() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("entities");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = concat!(
        "version: 2\n",
        "name: entities\n",
        "types:\n",
        "  entity:\n",
        "    protocols:\n",
        "      identifiable:\n",
        "        schemes:\n",
        "          ticker: ticker\n",
        "          cve: cve_id\n",
        "          ein: tax_ein\n",
        "    fields:\n",
        "      ticker: { type: text }\n",
        "      cve_id: { type: text }\n",
        "      tax_ein: { type: text }\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;
    let schema = KbSchema::parse_yaml(kb_yaml)?;

    let mut fields = BTreeMap::new();
    fields.insert("aliases".into(), json!(["Acme Holdings", "NSL-Alias"]));
    fields.insert("ticker".into(), json!("NSTL"));
    fields.insert("cve_id".into(), json!("CVE-2024-9876"));
    fields.insert("tax_ein".into(), json!("12-3456789"));
    std::fs::write(
        kb_dir.join("e-northstar.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "e-northstar",
            title: "Northstar Logistics",
            entry_type: "entity",
            summary: Some("Regional freight operator."),
            tags: &["transport".into()],
            fields: &fields,
            body: "Operates coastal rail depots.",
        }),
    )?;

    // Simulate opening a legacy 6-column idx_fts cache DB on disk and verify auto-upgrade.
    let db_path = tmp.path().join("legacy.db");
    {
        let raw_conn = rusqlite::Connection::open(&db_path)?;
        raw_conn.execute_batch(
            "CREATE VIRTUAL TABLE idx_fts USING fts5(
                kb UNINDEXED, id, title, summary, tags_text, body_text,
                tokenize = 'porter unicode61'
            );",
        )?;
    }

    let mut idx = SqliteIndex::open(&db_path)?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "entities",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: kb_yaml,
    })?;

    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["entities"]);
    for needle in [
        "\"Acme Holdings\"",
        "NSL-Alias",
        "NSTL",
        "CVE-2024-9876",
        "12-3456789",
    ] {
        let out = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: Some(needle.into()),
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(out.match_verdict, MatchVerdict::Strong, "needle={needle}");
        assert_eq!(out.total, 1, "needle={needle}");
        assert_eq!(out.hits[0].id, "e-northstar", "needle={needle}");
    }
    Ok(())
}

#[test]
fn legacy_populated_six_col_fts_db_upgrades_transparently_and_reindexes_aliases() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("legacykb");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = concat!(
        "version: 2\n",
        "name: legacykb\n",
        "types:\n",
        "  entity:\n",
        "    protocols:\n",
        "      identifiable:\n",
        "        schemes:\n",
        "          docket: docket_no\n",
        "    fields:\n",
        "      docket_no: { type: text }\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;
    let schema = KbSchema::parse_yaml(kb_yaml)?;

    let mut fields = BTreeMap::new();
    fields.insert("aliases".into(), json!(["Legacy Harbor Corp"]));
    fields.insert("docket_no".into(), json!("DKT-2026-4411"));
    std::fs::write(
        kb_dir.join("e-harbor.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "e-harbor",
            title: "Harbor Terminal",
            entry_type: "entity",
            summary: None,
            tags: &[],
            fields: &fields,
            body: "Port infrastructure entity.",
        }),
    )?;

    let db_path = tmp.path().join("populated-legacy.db");
    let src = KbDiskSource {
        kb_name: "legacykb",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: kb_yaml,
    };
    {
        let mut init_idx = SqliteIndex::open(&db_path)?;
        init_idx.sync_kb(&src)?;
    }

    // Downgrade idx_fts on disk to the legacy 6-column schema while leaving idx_kb_state
    // and idx_file_stat populated (simulating a pre-M3 index cache on disk).
    {
        let raw_conn = rusqlite::Connection::open(&db_path)?;
        raw_conn.execute_batch(
            "PRAGMA user_version = 0;
             DROP TABLE idx_fts;
             CREATE VIRTUAL TABLE idx_fts USING fts5(
                 kb UNINDEXED, id, title, summary, tags_text, body_text,
                 tokenize = 'porter unicode61'
             );
             INSERT INTO idx_fts (rowid, kb, id, title, summary, tags_text, body_text)
             SELECT entry_rowid, kb, id, title, COALESCE(summary, ''), '', '' FROM idx_entry;",
        )?;
        let kb_state_cnt: i64 =
            raw_conn.query_row("SELECT COUNT(*) FROM idx_kb_state", [], |r| r.get(0))?;
        assert_eq!(kb_state_cnt, 1);
    }

    // Reopening upgrades idx_fts to 8 columns and invalidates cached sync watermarks.
    let mut upgraded = SqliteIndex::open(&db_path)?;
    {
        let conn = upgraded.connection();
        let mut stmt = conn.prepare("PRAGMA table_info(idx_fts)")?;
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .filter_map(Result::ok)
            .collect();
        assert!(cols.iter().any(|c| c == "aliases_text"));
        assert!(cols.iter().any(|c| c == "identifiers_text"));
        let kb_state_after: i64 =
            conn.query_row("SELECT COUNT(*) FROM idx_kb_state", [], |r| r.get(0))?;
        let file_stat_after: i64 =
            conn.query_row("SELECT COUNT(*) FROM idx_file_stat", [], |r| r.get(0))?;
        assert_eq!(kb_state_after, 0);
        assert_eq!(file_stat_after, 0);
    }

    // Syncing repopulates aliases_text & identifiers_text without needing manual rebuild.
    let stats = upgraded.sync_kb(&src)?;
    assert_eq!(stats.files_indexed, 1);

    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["legacykb"]);
    for needle in ["\"Legacy Harbor Corp\"", "DKT-2026-4411", "DKT-2026*"] {
        let out = planner.execute_query(
            &upgraded,
            "lib",
            &scope,
            &QueryRequest {
                text: Some(needle.into()),
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(out.match_verdict, MatchVerdict::Strong, "needle={needle}");
        assert_eq!(out.total, 1, "needle={needle}");
        assert_eq!(out.hits[0].id, "e-harbor", "needle={needle}");
    }
    Ok(())
}
