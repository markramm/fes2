use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{ErrorCode, KbSchema, QueryOutcome, QueryRequest, ReadScope, WhereClause};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn proto_kb_yaml(name: &str) -> String {
    format!(
        r#"version: 2
name: {name}
relations:
  sources: {{ inverse: cited_by, epistemic_role: supports }}
types:
  contract:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      locatable: {{ lat: lat, lon: lon, address: address, country: country, region: region }}
      quantifiable:
        entries:
          - {{ slot: ceiling, value: ceiling_usd, unit: currency, kind: ceiling }}
          - {{ slot: per_diem, value: per_diem_usd, unit: currency, kind: per_diem }}
      financial:
        entries:
          - {{ slot: obligated, value: obligated_amt, unit: currency, kind: obligated }}
      identifiable:
        schemes: {{ uei: uei }}
      synthesizing: {{ spokes: sources }}
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      lat: {{ type: number }}
      lon: {{ type: number }}
      address: {{ type: text }}
      country: {{ type: text }}
      region: {{ type: text }}
      currency: {{ type: text }}
      ceiling_usd: {{ type: number }}
      per_diem_usd: {{ type: number }}
      obligated_amt: {{ type: number }}
      uei: {{ type: text }}
      sources: {{ type: ref_list }}
"#
    )
}

fn run_q(
    idx: &SqliteIndex,
    scope: &ReadScope,
    req: QueryRequest,
) -> Result<QueryOutcome, fes2_model::FesError> {
    QueryPlanner::default().execute_query(idx, "lib", scope, &req)
}

fn query_ids(
    idx: &SqliteIndex,
    scope: &ReadScope,
    exprs: &[&str],
) -> Result<Vec<String>, fes2_model::FesError> {
    let clauses = exprs
        .iter()
        .map(|s| WhereClause::parse_expr(s))
        .collect::<Result<Vec<_>, _>>()?;
    let out = run_q(
        idx,
        scope,
        QueryRequest {
            where_clauses: clauses,
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    Ok(out.hits.into_iter().map(|h| h.id).collect())
}

#[test]
fn negative_zero_huge_quantities_and_cross_kb_spoke() -> TestResult {
    let tmp = TempDir::new()?;
    let dir = tmp.path().join("edge");
    std::fs::create_dir_all(&dir)?;
    let yaml = proto_kb_yaml("edge");
    std::fs::write(dir.join("kb.yaml"), &yaml)?;
    for (id, val, spoke) in [
        ("q-neg", "-250.5", None),
        ("q-zero", "0.0", None),
        ("q-huge1", "15000000000000.0", Some("shared:ext-1")),
        ("q-huge2", "25000000000000.0", Some("shared:ext-2")),
    ] {
        let src = spoke.map_or(String::new(), |s| format!("sources: [\"{s}\"]\n"));
        std::fs::write(
            dir.join(format!("{id}.md")),
            format!(
                "---\nid: {id}\ntitle: {id}\ntype: contract\ncurrency: USD\nceiling_usd: {val}\n{src}---\n\nBody.\n"
            ),
        )?;
    }
    let schema = KbSchema::parse_yaml(&yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "edge",
        root_dir: &dir,
        schema: &schema,
        schema_raw: &yaml,
    })?;
    let scope = ReadScope::from_kbs(["edge"]);

    assert_eq!(
        query_ids(&idx, &scope, &["quantifiable.value<0"])?,
        ["q-neg"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["quantifiable.value=0"])?,
        ["q-zero"]
    );
    let neg_zero = run_q(
        &idx,
        &scope,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("quantifiable.value>=-250.5")?,
                WhereClause::parse_expr("quantifiable.value<=0")?,
            ],
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    let nz_ids: Vec<&str> = neg_zero.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(nz_ids, ["q-neg", "q-zero"]);
    let nz_agg = &neg_zero.aggregations["USD:ceiling"];
    assert_eq!(nz_agg.count, 2);
    assert_eq!(nz_agg.sum_micros, -250_500_000);
    assert_eq!(nz_agg.min_micros, -250_500_000);
    assert_eq!(nz_agg.max_micros, 0);

    // > 9e12 falls back to REAL `value` column so 2.5e13 is distinguished from 1.5e13
    assert_eq!(
        query_ids(&idx, &scope, &["quantifiable.value>20000000000000"])?,
        ["q-huge2"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["quantifiable.value>=10000000000000"])?,
        ["q-huge1", "q-huge2"]
    );
    assert_eq!(
        query_ids(&idx, &scope, &["synthesizing.spoke=shared:ext-1"])?,
        ["q-huge1"]
    );
    Ok(())
}

#[test]
fn stage3_multi_scheme_invalid_ops_and_unsupported_group_by() -> TestResult {
    let tmp2 = TempDir::new()?;
    let d2 = tmp2.path().join("ids");
    std::fs::create_dir_all(&d2)?;
    let yaml2 = r#"version: 2
name: ids
types:
  org:
    protocols:
      temporal: { start: start_date, end: end_date }
      locatable: { lat: lat, lon: lon }
      quantifiable:
        entries:
          - { slot: ceiling, value: ceiling_usd, unit: currency, kind: ceiling }
          - { slot: obligated, value: obligated_amt, unit: currency, kind: obligated }
      identifiable:
        schemes: { uei: uei, ein: ein }
    fields:
      start_date: { type: text }
      end_date: { type: text }
      lat: { type: number }
      lon: { type: number }
      currency: { type: text }
      ceiling_usd: { type: number }
      obligated_amt: { type: number }
      uei: { type: text }
      ein: { type: text }
"#;
    std::fs::write(d2.join("kb.yaml"), yaml2)?;
    std::fs::write(
        d2.join("o1.md"),
        "---\nid: o1\ntitle: Org 1\ntype: org\nuei: AAA-1\nein: 12-345\ncurrency: USD\nceiling_usd: 500\nobligated_amt: 100\n---\n\nOrg 1.\n",
    )?;
    std::fs::write(
        d2.join("o2.md"),
        "---\nid: o2\ntitle: Org 2\ntype: org\nuei: BBB-2\nein: 67-890\ncurrency: USD\nceiling_usd: 200\nobligated_amt: 150\n---\n\nOrg 2.\n",
    )?;
    let sc2 = KbSchema::parse_yaml(yaml2)?;
    let mut idx2 = SqliteIndex::open_in_memory()?;
    idx2.sync_kb(&KbDiskSource {
        kb_name: "ids",
        root_dir: &d2,
        schema: &sc2,
        schema_raw: yaml2,
    })?;
    let scope2 = ReadScope::from_kbs(["ids"]);

    // Multi-scheme identifiable.<scheme> clauses match independently on the same entry
    assert_eq!(
        query_ids(
            &idx2,
            &scope2,
            &["identifiable.uei=aaa-1", "identifiable.ein=12-345"]
        )?,
        ["o1"]
    );

    // Slotted sort `-quantifiable.ceiling.value` works cleanly alongside `--where quantifiable.obligated.value>=...`
    let slotted = run_q(
        &idx2,
        &scope2,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("quantifiable.obligated.value>=50")?],
            sort: Some("-quantifiable.ceiling.value".into()),
            ..QueryRequest::default()
        },
    )?;
    let s_ids: Vec<&str> = slotted.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(s_ids, vec!["o1", "o2"]);

    // Invalid operators on temporal.overlaps and locatable.within reject cleanly
    for bad in [
        "temporal.overlaps!=2025",
        "temporal.overlaps>=2025",
        "locatable.within!=40.7,-74.0,10km",
        "locatable.within>=40.7,-74.0,10km",
    ] {
        let err = run_q(
            &idx2,
            &scope2,
            QueryRequest {
                where_clauses: vec![WhereClause::parse_expr(bad)?],
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "for {bad}");
    }

    // Unsupported dotted group_by targets reject with InvalidArgument
    for bad_group in ["temporal.bogus", "quantifiable.value"] {
        let err = run_q(
            &idx2,
            &scope2,
            QueryRequest {
                group_by: Some(bad_group.into()),
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "for {bad_group}");
    }
    Ok(())
}
