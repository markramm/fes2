use fes2_index::{KbDiskSource, QueryExecCtx, QueryPlanner, SemanticQueryContext, SqliteIndex};
use fes2_model::{ErrorCode, KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const TIMELINE_KB_YAML: &str = r#"version: 2
name: pt
relations:
  related_events: { inverse: related_events }
  depends_on: { inverse: depended_on_by, topology: dag }
types:
  event:
    fields:
      date: { type: date }
      importance: { type: number }
      severity: { type: integer }
      status: { type: select, options: [open, closed] }
      related_events: { type: ref_list, target_types: [event], inverse: related_events }
      depends_on: { type: ref_list, target_types: [event], inverse: depended_on_by }
"#;

const LOC_KB_YAML: &str = r#"version: 2
name: geo
types:
  place:
    protocols:
      temporal: { point: date }
      locatable: { address: address, country: country }
    fields:
      date: { type: date }
      address: { type: text }
      country: { type: text }
      region_code: { type: text }
"#;

const SECRET_KB_YAML: &str = r#"version: 2
name: secret
relations:
  classified_link: { inverse: classified_by }
types:
  dossier:
    fields:
      clearance_level: { type: number }
      classified_link: { type: ref_list, target_types: [dossier], inverse: classified_by }
"#;

struct TestFixture {
    _tmp: TempDir,
    idx: SqliteIndex,
    pt_schema: KbSchema,
    geo_schema: KbSchema,
    secret_schema: KbSchema,
}

impl TestFixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let pt_dir = tmp.path().join("pt");
        let geo_dir = tmp.path().join("geo");
        let sec_dir = tmp.path().join("secret");
        for d in [&pt_dir, &geo_dir, &sec_dir] {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(pt_dir.join("kb.yaml"), TIMELINE_KB_YAML)?;
        std::fs::write(geo_dir.join("kb.yaml"), LOC_KB_YAML)?;
        std::fs::write(sec_dir.join("kb.yaml"), SECRET_KB_YAML)?;

        std::fs::write(
            pt_dir.join("evt-1.md"),
            "---\nid: evt-1\ntitle: Event One\ntype: event\ndate: 2025-03-10\nimportance: 9\nseverity: 5\nstatus: open\ndynamic_score: 42\nrelated_events: [evt-2]\n---\n\nEvent one.\n",
        )?;
        std::fs::write(
            pt_dir.join("evt-2.md"),
            "---\nid: evt-2\ntitle: Event Two\ntype: event\ndate: 2025-04-01\nimportance: 4\nseverity: 2\nstatus: closed\n---\n\nEvent two.\n",
        )?;
        std::fs::write(
            geo_dir.join("p-dc1.md"),
            "---\nid: p-dc1\ntitle: DC Office 1\ntype: place\ndate: 2025-03-15\naddress: \"Washington, DC\"\ncountry: US\nregion_code: DC\n---\n\nDC 1.\n",
        )?;
        std::fs::write(
            geo_dir.join("p-dc2.md"),
            "---\nid: p-dc2\ntitle: DC Office 2\ntype: place\ndate: 2025-03-20\naddress: \"Washington D.C.\"\ncountry: US\nregion_code: DC\n---\n\nDC 2.\n",
        )?;
        std::fs::write(
            geo_dir.join("p-nyc.md"),
            "---\nid: p-nyc\ntitle: NYC Office\ntype: place\ndate: 2025-03-25\naddress: \"New York, NY\"\ncountry: US\nregion_code: NY\n---\n\nNYC.\n",
        )?;
        std::fs::write(
            geo_dir.join("p-quote.md"),
            "---\nid: p-quote\ntitle: Quoted Place\ntype: place\ndate: 2025-03-26\naddress: 'St. John''s, NL'\ncountry: CA\nregion_code: NL\n---\n\nQuoted.\n",
        )?;
        std::fs::write(
            sec_dir.join("sec-1.md"),
            "---\nid: sec-1\ntitle: Top Secret\ntype: dossier\nclearance_level: 5\nclassified_link: [sec-2]\n---\n\nSecret 1.\n",
        )?;
        std::fs::write(
            sec_dir.join("sec-2.md"),
            "---\nid: sec-2\ntitle: Top Secret Two\ntype: dossier\nclearance_level: 5\n---\n\nSecret 2.\n",
        )?;

        let pt_schema = KbSchema::parse_yaml(TIMELINE_KB_YAML)?;
        let geo_schema = KbSchema::parse_yaml(LOC_KB_YAML)?;
        let secret_schema = KbSchema::parse_yaml(SECRET_KB_YAML)?;

        let mut idx = SqliteIndex::open_in_memory()?;
        idx.sync_kb(&KbDiskSource {
            kb_name: "pt",
            root_dir: &pt_dir,
            schema: &pt_schema,
            schema_raw: TIMELINE_KB_YAML,
        })?;
        idx.sync_kb(&KbDiskSource {
            kb_name: "geo",
            root_dir: &geo_dir,
            schema: &geo_schema,
            schema_raw: LOC_KB_YAML,
        })?;
        idx.sync_kb(&KbDiskSource {
            kb_name: "secret",
            root_dir: &sec_dir,
            schema: &secret_schema,
            schema_raw: SECRET_KB_YAML,
        })?;

        Ok(Self {
            _tmp: tmp,
            idx,
            pt_schema,
            geo_schema,
            secret_schema,
        })
    }

    fn exec(&self, kbs: &[&str], exprs: &[&str]) -> Result<QueryOutcome, fes2_model::FesError> {
        let mut schemas: BTreeMap<&str, &KbSchema> = BTreeMap::new();
        for &kb in kbs {
            match kb {
                "pt" => {
                    schemas.insert("pt", &self.pt_schema);
                }
                "geo" => {
                    schemas.insert("geo", &self.geo_schema);
                }
                "secret" => {
                    schemas.insert("secret", &self.secret_schema);
                }
                _ => {}
            }
        }
        let scope = ReadScope::from_kbs(kbs.iter().copied());
        let clauses = exprs
            .iter()
            .map(|e| WhereClause::parse_expr(e))
            .collect::<Result<Vec<_>, _>>()?;
        let sem = SemanticQueryContext::default();
        let ctx = QueryExecCtx {
            index: &self.idx,
            library_name: "test-lib",
            scope: &scope,
            semantic_ctx: &sem,
            schemas: Some(&schemas),
        };
        QueryPlanner::default().execute(
            &ctx,
            &QueryRequest {
                where_clauses: clauses,
                sort: Some("id:asc".into()),
                ..QueryRequest::default()
            },
        )
    }
}

#[test]
fn unknown_where_field_fails_loud_with_did_you_mean_and_allows_dynamic_and_partial_kbs(
) -> TestResult {
    let fx = TestFixture::new()?;

    // 1. Typo on declared field fails with InvalidArgument and ranked did_you_mean
    let err = fx.exec(&["pt"], &["importnce>=9"]).unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert_eq!(err.did_you_mean(), &["importance".to_owned()]);

    // 2. Dynamic field present in idx_field_scalar is allowed (not an error)
    let dyn_out = fx.exec(&["pt"], &["dynamic_score>=40"])?;
    assert_eq!(dyn_out.total, 1);
    assert_eq!(dyn_out.hits[0].id, "evt-1");

    // 3. Field present in `geo` (`region_code`) but absent in `pt`: succeeds & reports partial scope
    let partial = fx.exec(&["pt", "geo"], &["region_code=DC"])?;
    assert_eq!(partial.total, 2);
    assert!(
        partial
            .filters_dropped
            .iter()
            .any(|n| n.contains("region_code") && n.contains("pt")),
        "expected partial-KB note in filters_dropped, got {:?}",
        partial.filters_dropped
    );

    // 4. Secret KB field must NOT leak into `pt` scope or `did_you_mean`
    let sec_err = fx.exec(&["pt"], &["clearance_level>=1"]).unwrap_err();
    assert_eq!(sec_err.code, ErrorCode::InvalidArgument);
    assert!(
        !sec_err
            .did_you_mean()
            .iter()
            .any(|s| s == "clearance_level"),
        "secret field leaked: {:?}",
        sec_err.did_you_mean()
    );
    Ok(())
}

#[test]
fn non_numeric_comparison_against_declared_numeric_field_fails_loud() -> TestResult {
    let fx = TestFixture::new()?;

    for expr in [
        "importance>=nine",
        "importance=high",
        "importance IN 1,two,3",
        "severity<abc",
    ] {
        let err = fx.exec(&["pt"], &[expr]).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "expr={expr}");
        assert!(
            err.message
                .to_ascii_lowercase()
                .contains("expected a number"),
            "expected numeric hint in message for {expr}, got: {}",
            err.message
        );
    }

    // Valid numeric comparisons succeed
    let ok = fx.exec(&["pt"], &["importance>=9"])?;
    assert_eq!(ok.total, 1);
    assert_eq!(ok.hits[0].id, "evt-1");
    Ok(())
}

#[test]
fn unbound_protocol_fails_loud_and_partial_binding_reports_in_filters_dropped() -> TestResult {
    let fx = TestFixture::new()?;

    // `pt` has a `date` field but NO `protocols.temporal` binding -> fails loud
    let err = fx
        .exec(&["pt"], &["temporal.overlaps=2025-03"])
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert!(
        err.message.contains("temporal"),
        "unexpected message: {}",
        err.message
    );

    // `pt` does not bind `locatable` -> fails loud
    let loc_err = fx.exec(&["pt"], &["locatable.country=US"]).unwrap_err();
    assert_eq!(loc_err.code, ErrorCode::InvalidArgument);
    assert!(loc_err.message.contains("locatable"));

    // Multi-KB query where `geo` binds `temporal` and `pt` does not -> succeeds & notes partial scope
    let partial = fx.exec(&["pt", "geo"], &["temporal.overlaps=2025-03"])?;
    assert_eq!(partial.total, 4);
    assert!(
        partial
            .filters_dropped
            .iter()
            .any(|n| n.contains("temporal") && n.contains("pt")),
        "expected partial protocol note in filters_dropped, got {:?}",
        partial.filters_dropped
    );
    Ok(())
}

#[test]
fn unknown_graph_relation_and_missing_anchor_fail_loud_without_leaking_scope() -> TestResult {
    let fx = TestFixture::new()?;

    // 1. Relation typo fails with InvalidArgument and did_you_mean
    let rel_err = fx
        .exec(&["pt"], &["graph.reachable(relatd_events)=pt:evt-1"])
        .unwrap_err();
    assert_eq!(rel_err.code, ErrorCode::InvalidArgument);
    assert_eq!(rel_err.did_you_mean(), &["related_events".to_owned()]);

    // 2. Missing anchor entry fails with InvalidArgument
    let anchor_err = fx
        .exec(
            &["pt"],
            &["graph.reachable(related_events)=pt:no-such-entry"],
        )
        .unwrap_err();
    assert_eq!(anchor_err.code, ErrorCode::InvalidArgument);
    assert!(
        anchor_err.message.contains("no-such-entry"),
        "unexpected message: {}",
        anchor_err.message
    );

    // 3. Unreadable/secret KB anchor fails with identical InvalidArgument (never leaks existence)
    let sec_anchor_err = fx
        .exec(&["pt"], &["graph.reachable(related_events)=secret:sec-1"])
        .unwrap_err();
    assert_eq!(sec_anchor_err.code, ErrorCode::InvalidArgument);
    let bogus_kb_err = fx
        .exec(
            &["pt"],
            &["graph.reachable(related_events)=nonexistent:sec-1"],
        )
        .unwrap_err();
    assert_eq!(bogus_kb_err.code, ErrorCode::InvalidArgument);
    assert_eq!(
        sec_anchor_err.message.replace("secret:sec-1", "<ref>"),
        bogus_kb_err.message.replace("nonexistent:sec-1", "<ref>")
    );

    // 4. Secret KB relation must NOT leak into did_you_mean
    let sec_rel_err = fx
        .exec(&["pt"], &["graph.reachable(classified_link)=pt:evt-1"])
        .unwrap_err();
    assert_eq!(sec_rel_err.code, ErrorCode::InvalidArgument);
    assert!(
        !sec_rel_err
            .did_you_mean()
            .iter()
            .any(|r| r == "classified_link"),
        "secret relation leaked: {:?}",
        sec_rel_err.did_you_mean()
    );

    // 5. Valid relation + valid anchor succeeds
    let ok = fx.exec(&["pt"], &["graph.reachable(related_events)=pt:evt-1"])?;
    assert_eq!(ok.total, 1);
    assert_eq!(ok.hits[0].id, "evt-2");
    Ok(())
}

#[test]
fn quoted_in_list_handles_commas_escapes_and_rejects_unbalanced_quotes() -> TestResult {
    let fx = TestFixture::new()?;

    // Double-quoted CSV items with commas
    let out = fx.exec(
        &["geo"],
        &[r#"locatable.address IN "washington, dc","washington d.c""#],
    )?;
    let ids: Vec<&str> = out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, vec!["p-dc1", "p-dc2"]);

    // Single-quoted CSV items with spaces and escaped quotes
    let out_single = fx.exec(
        &["geo"],
        &[r#"locatable.address IN 'washington, dc', 'st. john\'s, nl'"#],
    )?;
    let ids_single: Vec<&str> = out_single.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids_single, vec!["p-dc1", "p-quote"]);

    // Unbalanced quotes and malformed trailing tokens must fail with InvalidArgument
    for bad in [
        r#"locatable.address IN "washington, dc"#,
        r#"locatable.address IN 'washington, dc"#,
        r#"locatable.address IN "washington, dc","washington d.c"#,
        r#"locatable.address IN "washington, dc"extra,boston"#,
        r#"locatable.address IN washington, dc""#,
        r#"locatable.address IN "washington, dc","#,
    ] {
        let err = fx.exec(&["geo"], &[bad]).unwrap_err();
        assert_eq!(
            err.code,
            ErrorCode::InvalidArgument,
            "expected error for {bad}"
        );
    }
    Ok(())
}

#[test]
fn schemaless_kb_validates_populated_dynamic_fields_and_mixed_libraries() -> TestResult {
    let fx = TestFixture::new()?;
    let tmp = TempDir::new()?;
    let loose_dir = tmp.path().join("loose");
    let empty_dir = tmp.path().join("empty_loose");
    std::fs::create_dir_all(&loose_dir)?;
    std::fs::create_dir_all(&empty_dir)?;
    std::fs::write(
        loose_dir.join("n1.md"),
        "---\nid: n1\ntitle: Loose Note\ntype: note\ncustom_tag: alpha\n---\n\nBody.\n",
    )?;
    let mut loose_schema = KbSchema::parse_yaml("version: 2\nname: loose\ntypes: {}\n")?;
    loose_schema.is_schemaless = true;
    let mut empty_schema = KbSchema::parse_yaml("version: 2\nname: empty_loose\ntypes: {}\n")?;
    empty_schema.is_schemaless = true;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "loose",
        root_dir: &loose_dir,
        schema: &loose_schema,
        schema_raw: "",
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "empty_loose",
        root_dir: &empty_dir,
        schema: &empty_schema,
        schema_raw: "",
    })?;

    // 1. Populated schema-less KB allows observed dynamic field and rejects typo with did_you_mean
    let mut loose_schemas = BTreeMap::new();
    loose_schemas.insert("loose", &loose_schema);
    let loose_scope = ReadScope::from_kbs(["loose"]);
    let sem = SemanticQueryContext::default();
    let loose_ctx = QueryExecCtx {
        index: &idx,
        library_name: "loose-lib",
        scope: &loose_scope,
        semantic_ctx: &sem,
        schemas: Some(&loose_schemas),
    };
    let ok = QueryPlanner::default().execute(
        &loose_ctx,
        &QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("custom_tag=alpha")?],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(ok.total, 1);

    let typo = QueryPlanner::default()
        .execute(
            &loose_ctx,
            &QueryRequest {
                where_clauses: vec![WhereClause::parse_expr("custom_tga=alpha")?],
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(typo.code, ErrorCode::InvalidArgument);
    assert_eq!(typo.did_you_mean(), &["custom_tag".to_owned()]);

    // 2. Empty 0-entry schema-less KB does not crash on undeclared fields
    let mut empty_schemas = BTreeMap::new();
    empty_schemas.insert("empty_loose", &empty_schema);
    let empty_scope = ReadScope::from_kbs(["empty_loose"]);
    let empty_ctx = QueryExecCtx {
        index: &idx,
        library_name: "empty-lib",
        scope: &empty_scope,
        semantic_ctx: &sem,
        schemas: Some(&empty_schemas),
    };
    let empty_out = QueryPlanner::default().execute(
        &empty_ctx,
        &QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("custom_undeclared=foo")?],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(empty_out.total, 0);

    // 3. Mixed [pt, empty_loose] still rejects `importnce>=9` (empty schemaless never masks typos!)
    let mut mixed_schemas = BTreeMap::new();
    mixed_schemas.insert("pt", &fx.pt_schema);
    mixed_schemas.insert("empty_loose", &empty_schema);
    let mixed_scope = ReadScope::from_kbs(["pt", "empty_loose"]);
    let mixed_ctx = QueryExecCtx {
        index: &fx.idx,
        library_name: "mixed-lib",
        scope: &mixed_scope,
        semantic_ctx: &sem,
        schemas: Some(&mixed_schemas),
    };
    let mixed_err = QueryPlanner::default()
        .execute(
            &mixed_ctx,
            &QueryRequest {
                where_clauses: vec![WhereClause::parse_expr("importnce>=9")?],
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(mixed_err.code, ErrorCode::InvalidArgument);
    assert_eq!(mixed_err.did_you_mean(), &["importance".to_owned()]);
    Ok(())
}
