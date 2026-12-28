use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, ErrorCode, InitTemplate, KbSchema, MatchVerdict, QueryOutcome,
    QueryRequest, ReadScope, WhereClause, WhereOperator,
};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

struct Fixture {
    _tmp: TempDir,
    idx: SqliteIndex,
    scope: ReadScope,
}

impl Fixture {
    fn query(&self, req: QueryRequest) -> Result<QueryOutcome, fes2_model::FesError> {
        QueryPlanner::default().execute_query(&self.idx, "lib", &self.scope, &req)
    }

    fn query_ids(&self, req: QueryRequest) -> Result<Vec<String>, fes2_model::FesError> {
        Ok(self.query(req)?.hits.into_iter().map(|h| h.id).collect())
    }
}

fn setup_fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let kb_yaml = render_init_kb_yaml("testkb", InitTemplate::Research);
    std::fs::write(root.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let mut f1 = BTreeMap::new();
    f1.insert("status".into(), json!("open"));
    f1.insert("date".into(), json!("2026-09-15"));
    f1.insert("importance".into(), json!(10));
    f1.insert("custom_blob".into(), json!("heavy payload"));
    std::fs::write(
        root.join("doc-alpr.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-alpr",
            title: "Gamma ALPR deployment",
            entry_type: "observation",
            summary: Some("Automated license plate readers."),
            tags: &["alpha".into(), "surveillance".into()],
            fields: &f1,
            body: "Local police signed a 287(g) agreement and used ALPR cameras.",
        }),
    )?;

    let mut f2 = BTreeMap::new();
    f2.insert("status".into(), json!("blocked"));
    f2.insert("date".into(), json!("2026-09-05"));
    f2.insert("importance".into(), json!(2));
    std::fs::write(
        root.join("doc-nlets.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-nlets",
            title: "Alpha NLETS query log",
            entry_type: "claim",
            summary: Some("Interstate data sharing."),
            tags: &["beta".into()],
            fields: &f2,
            body: "Queries routed through NLETS (see 287(g)) under memorandum.",
        }),
    )?;

    let mut f3 = BTreeMap::new();
    f3.insert("status".into(), json!("done"));
    f3.insert("date".into(), json!("2026-10-10"));
    f3.insert("importance".into(), json!(5));
    std::fs::write(
        root.join("doc-stopwords.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-stopwords",
            title: "Beta everyday prose",
            entry_type: "hypothesis",
            summary: Some("Unrelated document with stopwords."),
            tags: &["gamma".into()],
            fields: &f3,
            body: "This document mentions apples or oranges, bread and butter, and not much else.",
        }),
    )?;

    let mut f4 = BTreeMap::new();
    f4.insert("status".into(), json!("open"));
    std::fs::write(
        root.join("doc-nodate.md"),
        create_entry_markdown(&NewEntrySpec {
            id: "doc-nodate",
            title: "Delta undated note",
            entry_type: "synthesis",
            summary: None,
            tags: &["alpha".into()],
            fields: &f4,
            body: "Undated synthesis discussing ALPR and NLETS together.",
        }),
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "testkb",
        root_dir: root,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;

    Ok(Fixture {
        _tmp: tmp,
        idx,
        scope: ReadScope::from_kbs(["testkb"]),
    })
}

#[test]
fn compact_entry_hit_fields_by_default_and_selective_when_requested() -> TestResult {
    let fx = setup_fixture()?;

    let default_out = fx.query(QueryRequest {
        text: Some("ALPR".into()),
        ..QueryRequest::default()
    })?;
    assert!(!default_out.hits.is_empty());
    for hit in &default_out.hits {
        assert!(
            hit.fields.is_empty(),
            "default QueryRequest must leave EntryHit.fields empty, got {:?}",
            hit.fields
        );
    }

    let all_fields_out = fx.query(QueryRequest {
        text: Some("287(g)".into()),
        include_fields: true,
        ..QueryRequest::default()
    })?;
    let alpr_hit = all_fields_out
        .hits
        .iter()
        .find(|h| h.id == "doc-alpr")
        .ok_or("missing doc-alpr")?;
    assert_eq!(alpr_hit.fields.get("status"), Some(&json!("open")));
    assert_eq!(
        alpr_hit.fields.get("custom_blob"),
        Some(&json!("heavy payload"))
    );

    let selective_out = fx.query(QueryRequest {
        text: Some("ALPR".into()),
        fields: vec!["status".into(), "importance".into()],
        ..QueryRequest::default()
    })?;
    let hit = selective_out
        .hits
        .iter()
        .find(|h| h.id == "doc-alpr")
        .ok_or("missing doc-alpr")?;
    assert_eq!(hit.fields.len(), 2);
    assert_eq!(hit.fields.get("status"), Some(&json!("open")));
    assert_eq!(hit.fields.get("importance"), Some(&json!(10)));
    assert!(!hit.fields.contains_key("custom_blob"));
    assert!(!hit.fields.contains_key("date"));
    Ok(())
}

#[test]
fn boolean_or_and_not_and_parenthesized_snippet_highlights() -> TestResult {
    let fx = setup_fixture()?;

    let or_out = fx.query(QueryRequest {
        text: Some("ALPR OR NLETS".into()),
        ..QueryRequest::default()
    })?;
    assert_eq!(or_out.match_verdict, MatchVerdict::Strong);
    let ids: Vec<&str> = or_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert!(ids.contains(&"doc-alpr"));
    assert!(ids.contains(&"doc-nlets"));
    assert!(ids.contains(&"doc-nodate"));
    assert!(!ids.contains(&"doc-stopwords"));

    let and_fallback = fx.query(QueryRequest {
        text: Some("ALPR AND unicorn".into()),
        ..QueryRequest::default()
    })?;
    assert_eq!(and_fallback.match_verdict, MatchVerdict::Weak);
    let fb_ids: Vec<&str> = and_fallback.hits.iter().map(|h| h.id.as_str()).collect();
    assert!(fb_ids.contains(&"doc-alpr"));
    assert!(!fb_ids.contains(&"doc-stopwords"));

    let not_ids = fx.query_ids(QueryRequest {
        text: Some("ALPR NOT NLETS".into()),
        ..QueryRequest::default()
    })?;
    assert_eq!(not_ids, vec!["doc-alpr"]);

    for q in ["ALPR OR", "OR ALPR", "ALPR AND", "NOT ALPR", "AND OR NOT"] {
        let res_ids = fx.query_ids(QueryRequest {
            text: Some(q.into()),
            ..QueryRequest::default()
        })?;
        assert!(
            !res_ids.iter().any(|id| id == "doc-stopwords"),
            "query '{q}' matched stopword doc: {res_ids:?}"
        );
    }

    let lower_or = fx.query(QueryRequest {
        text: Some("apples or oranges".into()),
        ..QueryRequest::default()
    })?;
    assert_eq!(lower_or.match_verdict, MatchVerdict::Strong);
    assert_eq!(lower_or.hits[0].id, "doc-stopwords");

    let paren_out = fx.query(QueryRequest {
        text: Some("287(g)".into()),
        ..QueryRequest::default()
    })?;
    assert_eq!(paren_out.total, 2);
    for hit in &paren_out.hits {
        let snip = hit.snippet.as_deref().ok_or("expected snippet")?;
        assert!(snip.contains("[287(g)]"), "got: {snip}");
        assert!(!snip.contains("[287(g])"), "broken highlight: {snip}");
        if hit.id == "doc-nlets" {
            assert!(snip.contains("(see [287(g)])"), "got: {snip}");
        }
    }
    Ok(())
}

#[test]
fn rich_where_operators_numeric_and_strict_validation() -> TestResult {
    let fx = setup_fixture()?;

    for where_clauses in [
        vec![WhereClause::from_legacy_pair("date", ">=2026-09-01")?],
        vec![WhereClause::from_legacy_pair("date>", "2026-09-01")?],
    ] {
        let out = fx.query(QueryRequest {
            where_clauses,
            ..QueryRequest::default()
        })?;
        assert_eq!(out.total, 3);
    }

    let range_ids = fx.query_ids(QueryRequest {
        where_clauses: vec![
            WhereClause::from_legacy_pair("date", ">=2026-09-01")?,
            WhereClause::from_legacy_pair("date<", "2026-09-30")?,
        ],
        ..QueryRequest::default()
    })?;
    assert_eq!(range_ids, vec!["doc-alpr", "doc-nlets"]);

    let num_ids = fx.query_ids(QueryRequest {
        where_clauses: vec![WhereClause::new("importance", WhereOperator::Gt, "3")],
        ..QueryRequest::default()
    })?;
    assert_eq!(num_ids, vec!["doc-alpr", "doc-stopwords"]);

    let lt_ids = fx.query_ids(QueryRequest {
        where_clauses: vec![WhereClause::new("importance", WhereOperator::Lt, "10")],
        ..QueryRequest::default()
    })?;
    assert_eq!(lt_ids, vec!["doc-nlets", "doc-stopwords"]);

    for clause in [("status", "!=done"), ("status!", "done")] {
        let ne_ids = fx.query_ids(QueryRequest {
            where_clauses: vec![WhereClause::from_legacy_pair(clause.0, clause.1)?],
            ..QueryRequest::default()
        })?;
        assert_eq!(ne_ids, vec!["doc-alpr", "doc-nlets", "doc-nodate"]);
    }

    for in_expr in ["in:open,blocked", "IN open,blocked"] {
        let in_out = fx.query(QueryRequest {
            where_clauses: vec![WhereClause::from_legacy_pair("status", in_expr)?],
            ..QueryRequest::default()
        })?;
        assert_eq!(in_out.total, 3);
    }

    let tag_ne_ids = fx.query_ids(QueryRequest {
        where_clauses: vec![WhereClause::new("tags", WhereOperator::Ne, "alpha")],
        ..QueryRequest::default()
    })?;
    assert_eq!(tag_ne_ids, vec!["doc-nlets", "doc-stopwords"]);

    let imp_in_ids = fx.query_ids(QueryRequest {
        where_clauses: vec![WhereClause::new("importance", WhereOperator::In, "2,10")],
        ..QueryRequest::default()
    })?;
    assert_eq!(imp_in_ids, vec!["doc-alpr", "doc-nlets"]);

    for bad in [
        ("", "open"),
        ("status", ""),
        ("date", ">="),
        ("status", "in:"),
        ("status~", "open"),
        ("status", "~open"),
        ("status", "==open"),
        ("date>", ">2026-09-01"),
    ] {
        let err = WhereClause::from_legacy_pair(bad.0, bad.1).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "for {bad:?}: {err:?}");
    }
    let bad_direct = fx
        .query(QueryRequest {
            where_clauses: vec![WhereClause::new("status", WhereOperator::Within, "open")],
            ..QueryRequest::default()
        })
        .unwrap_err();
    assert_eq!(bad_direct.code, ErrorCode::InvalidArgument);
    Ok(())
}

#[test]
fn multi_value_types_tags_since_until_and_sorting() -> TestResult {
    let fx = setup_fixture()?;

    assert_eq!(
        fx.query_ids(QueryRequest {
            entry_types: vec!["observation".into(), "claim".into()],
            ..QueryRequest::default()
        })?,
        vec!["doc-alpr", "doc-nlets"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            tags: vec!["beta".into(), "gamma".into()],
            ..QueryRequest::default()
        })?,
        vec!["doc-nlets", "doc-stopwords"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            entry_type: Some("observation".into()),
            entry_types: vec!["claim".into()],
            tag: Some("alpha".into()),
            tags: vec!["beta".into()],
            ..QueryRequest::default()
        })?,
        vec!["doc-alpr", "doc-nlets"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            since: Some("2026-09-01".into()),
            until: Some("2026-09-30".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-alpr", "doc-nlets"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("date".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-stopwords", "doc-alpr", "doc-nlets", "doc-nodate"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("date:asc".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-nlets", "doc-alpr", "doc-stopwords", "doc-nodate"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("importance".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-alpr", "doc-stopwords", "doc-nlets", "doc-nodate"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("importance:asc".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-nlets", "doc-stopwords", "doc-alpr", "doc-nodate"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("title".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-nlets", "doc-stopwords", "doc-nodate", "doc-alpr"]
    );
    assert_eq!(
        fx.query_ids(QueryRequest {
            sort: Some("id".into()),
            ..QueryRequest::default()
        })?,
        vec!["doc-alpr", "doc-nlets", "doc-nodate", "doc-stopwords"]
    );

    let paged = fx.query(QueryRequest {
        sort: Some("importance:desc".into()),
        offset: 1,
        limit: 1,
        ..QueryRequest::default()
    })?;
    assert_eq!(paged.total, 4);
    assert_eq!(paged.hits.len(), 1);
    assert_eq!(paged.hits[0].id, "doc-stopwords");

    let bad_sort = fx
        .query(QueryRequest {
            sort: Some("bogus".into()),
            ..QueryRequest::default()
        })
        .unwrap_err();
    assert_eq!(bad_sort.code, ErrorCode::InvalidArgument);
    Ok(())
}
