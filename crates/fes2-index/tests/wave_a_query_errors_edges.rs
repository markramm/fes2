use fes2_index::{KbDiskSource, QueryExecCtx, QueryPlanner, SemanticQueryContext, SqliteIndex};
use fes2_model::{ErrorCode, KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const PT_YAML: &str = r#"version: 2
name: pt
relations:
  related_events: { inverse: related_events }
types:
  event:
    fields:
      date: { type: date }
      importance: { type: number }
      label: { type: text }
      related_events: { type: ref_list, target_types: [event], inverse: related_events }
"#;

const FIN_YAML: &str = r#"version: 2
name: fin
types:
  award:
    protocols:
      temporal: { point: date }
      locatable: { country: country, address: address }
      financial:
        value: amount
        unit: currency
        kind: award
    fields:
      date: { type: date }
      country: { type: text }
      address: { type: text }
      amount: { type: number }
      currency: { type: text }
"#;

const SECRET_YAML: &str = r#"version: 2
name: secret
types:
  vault:
    fields:
      secret_code: { type: text }
"#;

struct EdgeFixture {
    _tmp: TempDir,
    idx: SqliteIndex,
    pt_schema: KbSchema,
    fin_schema: KbSchema,
    secret_schema: KbSchema,
}

impl EdgeFixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let pt_dir = tmp.path().join("pt");
        let fin_dir = tmp.path().join("fin");
        let sec_dir = tmp.path().join("secret");
        for d in [&pt_dir, &fin_dir, &sec_dir] {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(pt_dir.join("kb.yaml"), PT_YAML)?;
        std::fs::write(fin_dir.join("kb.yaml"), FIN_YAML)?;
        std::fs::write(sec_dir.join("kb.yaml"), SECRET_YAML)?;

        std::fs::write(
            pt_dir.join("e-neg.md"),
            "---\nid: e-neg\ntitle: Negative Score\ntype: event\nsummary: Alpha summary\naliases: [\"Neg Alias\"]\ndate: 2025-03-01\nimportance: -2\nlabel: \"(alpha)\"\nrelated_events: [e-dec]\n---\n\nBody.\n",
        )?;
        std::fs::write(
            pt_dir.join("e-dec.md"),
            "---\nid: e-dec\ntitle: Decimal Score\ntype: event\nsummary: Beta summary\ndate: 2025-03-02\nimportance: 3.14\nlabel: \"café, \\\\path\"\n---\n\nBody.\n",
        )?;
        std::fs::write(
            pt_dir.join("e-paren.md"),
            "---\nid: e-paren\ntitle: Paren Label\ntype: event\ndate: 2025-03-03\nimportance: 0\nlabel: \"(beta)\"\n---\n\nBody.\n",
        )?;
        std::fs::write(
            fin_dir.join("a-1.md"),
            "---\nid: a-1\ntitle: Award One\ntype: award\ndate: 2025-03-10\ncountry: US\naddress: \"Washington, DC\"\namount: 500\ncurrency: USD\n---\n\nAward.\n",
        )?;
        std::fs::write(
            sec_dir.join("sec-1.md"),
            "---\nid: sec-1\ntitle: Secret Vault\ntype: vault\nsecret_code: xyz\n---\n\nSecret.\n",
        )?;

        let pt_schema = KbSchema::parse_yaml(PT_YAML)?;
        let fin_schema = KbSchema::parse_yaml(FIN_YAML)?;
        let secret_schema = KbSchema::parse_yaml(SECRET_YAML)?;

        let mut idx = SqliteIndex::open_in_memory()?;
        for (name, dir, schema, raw) in [
            ("pt", &pt_dir, &pt_schema, PT_YAML),
            ("fin", &fin_dir, &fin_schema, FIN_YAML),
            ("secret", &sec_dir, &secret_schema, SECRET_YAML),
        ] {
            idx.sync_kb(&KbDiskSource {
                kb_name: name,
                root_dir: dir,
                schema,
                schema_raw: raw,
            })?;
        }
        Ok(Self {
            _tmp: tmp,
            idx,
            pt_schema,
            fin_schema,
            secret_schema,
        })
    }

    fn exec_req(
        &self,
        kbs: &[&str],
        req: QueryRequest,
    ) -> Result<QueryOutcome, fes2_model::FesError> {
        let mut schemas: BTreeMap<&str, &KbSchema> = BTreeMap::new();
        for &kb in kbs {
            match kb {
                "pt" => {
                    schemas.insert("pt", &self.pt_schema);
                }
                "fin" => {
                    schemas.insert("fin", &self.fin_schema);
                }
                "secret" => {
                    schemas.insert("secret", &self.secret_schema);
                }
                _ => {}
            }
        }
        let scope = ReadScope::from_kbs(kbs.iter().copied());
        let sem = SemanticQueryContext::default();
        let ctx = QueryExecCtx {
            index: &self.idx,
            library_name: "edge-lib",
            scope: &scope,
            semantic_ctx: &sem,
            schemas: Some(&schemas),
        };
        QueryPlanner::default().execute(&ctx, &req)
    }

    fn exec(&self, kbs: &[&str], exprs: &[&str]) -> Result<QueryOutcome, fes2_model::FesError> {
        let clauses = exprs
            .iter()
            .map(|e| WhereClause::parse_expr(e))
            .collect::<Result<Vec<_>, _>>()?;
        self.exec_req(
            kbs,
            QueryRequest {
                where_clauses: clauses,
                sort: Some("id:asc".into()),
                ..QueryRequest::default()
            },
        )
    }
}

#[test]
fn universal_builtin_columns_and_rejected_top_level_flags_and_non_universal_fields() -> TestResult {
    let fx = EdgeFixture::new()?;

    // True universal builtins work in --where: path, summary, type
    assert_eq!(fx.exec(&["pt"], &["path=e-neg.md"])?.total, 1);
    assert_eq!(fx.exec(&["pt"], &["summary=Alpha summary"])?.total, 1);
    assert_eq!(fx.exec(&["pt"], &["type=event"])?.total, 3);

    // Top-level CLI/API flags are NOT --where fields -> fail loud with actionable suggestion
    let ep_err = fx.exec(&["pt"], &["epistemic_state=verified"]).unwrap_err();
    assert_eq!(ep_err.code, ErrorCode::InvalidArgument);
    assert!(ep_err.suggestion().is_some_and(|s| s.contains("epistemic")));

    let meta_err = fx.exec(&["pt"], &["has_meta=true"]).unwrap_err();
    assert_eq!(meta_err.code, ErrorCode::InvalidArgument);
    assert!(meta_err
        .suggestion()
        .is_some_and(|s| s.contains("has_meta")));

    // Non-universal field `importance` on `fin` (which does not declare it) fails loud & never suggests phantom `importance`
    let fin_imp = fx.exec(&["fin"], &["importance>=9"]).unwrap_err();
    assert_eq!(fin_imp.code, ErrorCode::InvalidArgument);
    let fin_typo = fx.exec(&["fin"], &["importnce>=9"]).unwrap_err();
    assert_eq!(fin_typo.code, ErrorCode::InvalidArgument);
    assert!(
        !fin_typo.did_you_mean().iter().any(|s| s == "importance"),
        "phantom universal field leaked into did_you_mean: {:?}",
        fin_typo.did_you_mean()
    );
    Ok(())
}

#[test]
fn numeric_negatives_decimals_nan_and_in_list_utf8_escapes_parens_and_quotes() -> TestResult {
    let fx = EdgeFixture::new()?;

    // Negative and decimal comparisons succeed on declared numeric field
    assert_eq!(fx.exec(&["pt"], &["importance>=-3.5"])?.total, 3);
    assert_eq!(fx.exec(&["pt"], &["importance IN -2, 0, 3.14"])?.total, 3);

    // Non-numeric != and NaN fail loud
    for bad in ["importance!=nine", "importance>=NaN", "importance>=inf"] {
        let err = fx.exec(&["pt"], &[bad]).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "bad={bad}");
        assert!(err.message.contains("expected a number"));
    }

    // Balanced outer parens vs sibling parens `(alpha), (beta)`
    let paren_out = fx.exec(&["pt"], &["label IN (alpha), (beta)"])?;
    let paren_ids: Vec<&str> = paren_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(paren_ids, vec!["e-neg", "e-paren"]);

    // Multi-byte UTF-8 and escaped backslash inside quoted IN item
    let utf8_out = fx.exec(&["pt"], &[r#"label IN "café, \\path","(beta)""#])?;
    let utf8_ids: Vec<&str> = utf8_out.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(utf8_ids, vec!["e-dec", "e-paren"]);

    // Symmetric trailing single quote in unquoted IN item fails loud
    let single_err = fx
        .exec(&["fin"], &["locatable.address IN washington, dc'"])
        .unwrap_err();
    assert_eq!(single_err.code, ErrorCode::InvalidArgument);
    Ok(())
}

#[test]
fn protocols_financial_group_by_sort_prefix_typos_graph_via_and_universal_projections() -> TestResult
{
    let fx = EdgeFixture::new()?;

    // `financial.*` works on bound KB `fin` and fails with 'financial' label on unbound KB `pt`
    assert_eq!(fx.exec(&["fin"], &["financial.value>=100"])?.total, 1);
    let fin_err = fx.exec(&["pt"], &["financial.value>=100"]).unwrap_err();
    assert_eq!(fin_err.code, ErrorCode::InvalidArgument);
    assert!(fin_err.message.contains("financial"), "{}", fin_err.message);

    // Universal projections (`verifiable.state`, `alias`) succeed on 0-protocol KB `pt`
    assert_eq!(fx.exec(&["pt"], &["alias=neg alias"])?.total, 1);
    assert_eq!(fx.exec(&["pt"], &["verifiable.state=fresh"])?.total, 0);

    // `graph.via.temporal.overlaps` fails loud when zero searched KBs bind `temporal`
    let via_err = fx
        .exec(
            &["pt"],
            &[
                "graph.reachable(related_events)=pt:e-neg",
                "graph.via.temporal.overlaps=2025-03",
            ],
        )
        .unwrap_err();
    assert_eq!(via_err.code, ErrorCode::InvalidArgument);
    assert!(via_err.message.contains("temporal"));

    // Unbound `--group-by` and `--sort` protocol targets fail loud on `pt`
    let gb_err = fx
        .exec_req(
            &["pt"],
            QueryRequest {
                group_by: Some("locatable.country".into()),
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(gb_err.code, ErrorCode::InvalidArgument);
    assert!(gb_err.message.contains("locatable"));

    let sort_err = fx
        .exec_req(
            &["pt"],
            QueryRequest {
                sort: Some("temporal.start:asc".into()),
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(sort_err.code, ErrorCode::InvalidArgument);
    assert!(sort_err.message.contains("temporal"));

    // Partial multi-KB `--group-by` reports unbound KB in `filters_dropped`
    let gb_partial = fx.exec_req(
        &["pt", "fin"],
        QueryRequest {
            group_by: Some("financial.unit".into()),
            ..QueryRequest::default()
        },
    )?;
    assert!(
        gb_partial
            .filters_dropped
            .iter()
            .any(|n| n.contains("financial") && n.contains("pt")),
        "{:?}",
        gb_partial.filters_dropped
    );

    // Unsupported protocol column in `--group-by` and `--sort` includes `did_you_mean`
    let bad_gb = fx
        .exec_req(
            &["fin"],
            QueryRequest {
                group_by: Some("locatable.countr".into()),
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(bad_gb.code, ErrorCode::InvalidArgument);
    assert_eq!(bad_gb.did_you_mean()[0], "locatable.country");

    let bad_sort = fx
        .exec_req(
            &["fin"],
            QueryRequest {
                sort: Some("temporal.strt".into()),
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
    assert_eq!(bad_sort.code, ErrorCode::InvalidArgument);
    assert_eq!(bad_sort.did_you_mean()[0], "temporal.start");

    // Protocol prefix typo suggests bound protocol target
    let pfx_err = fx
        .exec(&["fin"], &["tempral.overlaps=2025-03"])
        .unwrap_err();
    assert_eq!(pfx_err.code, ErrorCode::InvalidArgument);
    assert_eq!(pfx_err.did_you_mean()[0], "temporal.overlaps");

    // Unqualified out-of-scope graph seed (`=sec-1` under `pt` scope) fails identically to missing seed
    let out_seed = fx
        .exec(&["pt"], &["graph.reachable(related_events)=sec-1"])
        .unwrap_err();
    let missing_seed = fx
        .exec(&["pt"], &["graph.reachable(related_events)=no-such-id"])
        .unwrap_err();
    assert_eq!(out_seed.code, ErrorCode::InvalidArgument);
    assert_eq!(
        out_seed.message.replace("sec-1", "<id>"),
        missing_seed.message.replace("no-such-id", "<id>")
    );
    Ok(())
}
