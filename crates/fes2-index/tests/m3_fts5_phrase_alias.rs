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
        "\"unclosed phrase",
        "municipal \"unclosed conduit",
        "*",
        "***",
        "---*",
        "\"\"*",
        "foo-*",
        "287(g)*",
        "()",
        "(((",
        ")))",
        "AND",
        "OR",
        "NOT",
        "AND OR NOT",
        "title:municipal",
        "NEAR(municipal bond)",
        "^municipal",
        "municipal + bond - audit",
        "(\"unclosed",
        "\"municipal\" )",
    ] {
        let out = run(hostile)?;
        assert!(out.total <= 3, "hostile query {hostile:?} failed cleanly");
    }
    let unclosed_hit = run("municipal \"unclosed conduit")?;
    assert!(unclosed_hit.total >= 1);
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
