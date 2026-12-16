use chrono::Utc;
use fes2_index::{KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    EntryId, ErrorCode, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, QueryOutcome,
    QueryRequest, ReadScope, WhereClause,
};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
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

fn setup_m2b2_fixture() -> Result<(TempDir, SqliteIndex), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub");
    let sec_dir = tmp.path().join("secret");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    let pub_yaml = proto_kb_yaml("pub");
    let sec_yaml = proto_kb_yaml("secret");
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;

    write_pub_contracts(&pub_dir)?;

    // secret KB entry must never leak into ReadScope(["pub"])
    std::fs::write(
        sec_dir.join("sec-1.md"),
        concat!(
            "---\n",
            "id: sec-1\n",
            "title: Secret Contract\n",
            "type: contract\n",
            "lat: -18.1416\n",
            "lon: 179.95\n",
            "currency: USD\n",
            "ceiling_usd: 9999999.0\n",
            "obligated_amt: 9999999.0\n",
            "---\n\nSecret.\n"
        ),
    )?;

    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub",
        root_dir: &pub_dir,
        schema: &pub_schema,
        schema_raw: &pub_yaml,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &sec_schema,
        schema_raw: &sec_yaml,
    })?;
    Ok((tmp, idx))
}

fn write_pub_contracts(pub_dir: &Path) -> TestResult {
    // c-a: high ceiling (500_000), LOW per_diem (50) -> must NOT match per_diem>=100!
    std::fs::write(
        pub_dir.join("c-a.md"),
        concat!(
            "---\n",
            "id: c-a\n",
            "title: Alpha Contract\n",
            "type: contract\n",
            "aliases: [\"Acme North\"]\n",
            "start_date: \"2024-03-01\"\n",
            "end_date: \"2024-11-30\"\n",
            "lat: -18.1416\n",
            "lon: 179.95\n",
            "address: \"100 Harbor Way\"\n",
            "country: FJ\n",
            "region: Central\n",
            "currency: usd\n",
            "ceiling_usd: 500000.0\n",
            "per_diem_usd: 50.0\n",
            "obligated_amt: 120000.5\n",
            "uei: \"UEI-AAA-1\"\n",
            "sources: [\"spoke-one\"]\n",
            "---\n\nContract Alpha.\n"
        ),
    )?;

    // c-b: low ceiling (10_000), HIGH per_diem (150) -> MUST match per_diem>=100 + kind=per_diem
    let cb_md = concat!(
        "---\n",
        "id: c-b\n",
        "title: Beta Contract\n",
        "type: contract\n",
        "aliases: [\"Beta Co\"]\n",
        "start_date: \"2025-01-10\"\n",
        "lat: -18.1416\n",
        "lon: -179.95\n",
        "address: \"100 Harbor Way.\"\n",
        "country: NZ\n",
        "region: Auckland\n",
        "currency: USD\n",
        "ceiling_usd: 10000.0\n",
        "per_diem_usd: 150.0\n",
        "obligated_amt: 80000.25\n",
        "uei: \"UEI-BBB-2\"\n",
        "sources: [\"spoke-two\"]\n",
        "---\n\nContract Beta.\n"
    );
    std::fs::write(pub_dir.join("c-b.md"), cb_md)?;

    // c-c: EUR contract in NYC, tier 1A verified
    std::fs::write(
        pub_dir.join("c-c.md"),
        concat!(
            "---\n",
            "id: c-c\n",
            "title: Gamma Euro Contract\n",
            "type: contract\n",
            "start_date: \"2025-06-01\"\n",
            "end_date: \"2026-02-01\"\n",
            "lat: 40.7128\n",
            "lon: -74.006\n",
            "address: \"200 Liberty St\"\n",
            "country: US\n",
            "region: NY\n",
            "currency: EUR\n",
            "ceiling_usd: 25000.0\n",
            "obligated_amt: 20000.0\n",
            "---\n\nContract Gamma.\n"
        ),
    )?;

    // Verify c-b so verifiable.state=fresh / source_tier=1A can filter it
    let parsed_cb = parse_entry(cb_md)?;
    let hash_cb = compute_target_hash(&parsed_cb, &MetaAnchorTarget::Entry, None)?;
    append_verif(pub_dir, "c-b", hash_cb)?;
    Ok(())
}

fn append_verif(root: &Path, eid: &str, value_hash: String) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse_lenient(eid)?;
    let rec = MetaRecord {
        id: "v-1".into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some(value_hash),
        source_ref: Some("usaspending".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::from([
            ("source_tier".into(), serde_json::json!("1A")),
            ("as_of".into(), serde_json::json!("2025-02-01")),
        ]),
        note: "verified".into(),
    };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(meta_dir.join(id.encoded_meta_filename()))?;
    f.write_all(encode_meta_jsonl_line(&rec)?.as_bytes())?;
    Ok(())
}

fn run_q(idx: &SqliteIndex, scope: &ReadScope, req: QueryRequest) -> Result<QueryOutcome, fes2_model::FesError> {
    QueryPlanner::default().execute_query(idx, "lib", scope, &req)
}

#[test]
fn same_row_tuple_correlation_and_unit_partitioned_aggregations() -> TestResult {
    let (_tmp, idx) = setup_m2b2_fixture()?;
    let pub_scope = ReadScope::from_kbs(["pub"]);

    // 1. Cross-row false positive prevention: c-a has ceiling=500k + per_diem=50;
    // querying quantifiable.kind=per_diem AND quantifiable.value>=100 must match ONLY c-b!
    let corr = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("quantifiable.kind=per_diem")?,
                WhereClause::parse_expr("quantifiable.value>=100")?,
            ],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(corr.total, 1);
    assert_eq!(corr.hits.len(), 1);
    assert_eq!(corr.hits[0].id, "c-b");
    assert!(corr.match_basis.contains(&"protocol_projections".to_owned()));
    // Rate rows (per_diem, summable=false) MUST NOT be summed into aggregations!
    assert!(corr.aggregations.is_empty());

    // 2. Unit+kind partitioned aggregations across all pub contracts (excludes secret KB and per_diem rates)
    let all_pub = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            entry_type: Some("contract".into()),
            limit: 1, // test pagination still aggregates across full filtered match set!
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(all_pub.total, 3);
    assert_eq!(all_pub.hits.len(), 1);
    assert!(!all_pub.aggregations.contains_key("USD:per_diem"));

    let usd_ceil = &all_pub.aggregations["USD:ceiling"];
    assert_eq!(usd_ceil.count, 2);
    assert_eq!(usd_ceil.entry_count, 2);
    assert_eq!(usd_ceil.sum_micros, 510_000_000_000);
    assert_eq!(usd_ceil.min_micros, 10_000_000_000);
    assert_eq!(usd_ceil.max_micros, 500_000_000_000);

    let usd_ob = &all_pub.aggregations["USD:obligated"];
    assert_eq!(usd_ob.count, 2);
    assert_eq!(usd_ob.sum_micros, 200_000_750_000);

    let eur_ob = &all_pub.aggregations["EUR:obligated"];
    assert_eq!(eur_ob.count, 1);
    assert_eq!(eur_ob.sum_micros, 20_000_000_000);

    // 3. 3-segment slot scoping (`quantifiable.ceiling.value>=100000`) & `financial.*` alias
    let scoped_slot = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("quantifiable.ceiling.value>=100000")?],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(scoped_slot.total, 1);
    assert_eq!(scoped_slot.hits[0].id, "c-a");
    assert_eq!(scoped_slot.aggregations.len(), 1);
    assert_eq!(scoped_slot.aggregations["USD:ceiling"].sum_micros, 500_000_000_000);

    let scoped_alias = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("quantifiable.ceiling.value>=100000")?,
                WhereClause::parse_expr("financial.unit=USD")?,
            ],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(scoped_alias.total, 1);
    assert_eq!(scoped_alias.hits[0].id, "c-a");
    assert_eq!(scoped_alias.aggregations.len(), 2);
    assert_eq!(scoped_alias.aggregations["USD:ceiling"].sum_micros, 500_000_000_000);
    assert_eq!(scoped_alias.aggregations["USD:obligated"].sum_micros, 120_000_500_000);
    Ok(())
}

#[test]
fn temporal_locatable_within_distance_sort_and_protocol_facets() -> TestResult {
    let (_tmp, idx) = setup_m2b2_fixture()?;
    let pub_scope = ReadScope::from_kbs(["pub"]);

    // 1. Temporal overlap: 2025 matches c-b (open-ended from 2025-01-10) and c-c (2025-06..2026-02), excludes c-a (2024)
    let t_2025 = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("temporal.overlaps=2025")?],
            sort: Some("temporal.start:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    let t_ids: Vec<&str> = t_2025.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(t_ids, vec!["c-b", "c-c"]);

    // 2. Closed range overlap 2024-11-01..2025-01-15 matches c-a (ends 2024-11-30) and c-b (starts 2025-01-10)
    let t_range = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("temporal OVERLAPS 2024-11-01..2025-01-15")?],
            sort: Some("id:asc".into()),
            ..QueryRequest::default()
        },
    )?;
    let r_ids: Vec<&str> = t_range.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(r_ids, vec!["c-a", "c-b"]);

    // 3. Antimeridian locatable.within + sort by locatable.distance + group_by locatable.address
    let geo = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("locatable.within=-18.1416,179.99,20km")?],
            sort: Some("locatable.distance:asc".into()),
            group_by: Some("locatable.address".into()),
            ..QueryRequest::default()
        },
    )?;
    let g_ids: Vec<&str> = geo.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(g_ids, vec!["c-a", "c-b"]);
    assert_eq!(geo.facets["locatable.address"][0].value, "100 harbor way");
    assert_eq!(geo.facets["locatable.address"][0].count, 2);

    // 4. Same-row locatable correlation: within antimeridian + country=NZ -> only c-b
    let geo_nz = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("locatable WITHIN -18.1416,179.99,20km")?,
                WhereClause::parse_expr("locatable.country=NZ")?,
            ],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(geo_nz.total, 1);
    assert_eq!(geo_nz.hits[0].id, "c-b");
    Ok(())
}

#[test]
fn identifier_alias_synthesizing_verifiable_sorting_and_errors() -> TestResult {
    let (_tmp, idx) = setup_m2b2_fixture()?;
    let pub_scope = ReadScope::from_kbs(["pub"]);

    // Identifiable scheme shorthand, alias, synthesizing spoke, and verifiable state
    let by_ident = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("identifiable.uei=uei-bbb-2")?,
                WhereClause::parse_expr("alias=beta co")?,
                WhereClause::parse_expr("synthesizing.spoke=spoke-two")?,
                WhereClause::parse_expr("verifiable.state=fresh")?,
                WhereClause::parse_expr("verifiable.source_tier=1A")?,
            ],
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(by_ident.total, 1);
    assert_eq!(by_ident.hits[0].id, "c-b");

    // Projected sort by -quantifiable.ceiling.value
    let sorted = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            entry_type: Some("contract".into()),
            sort: Some("-quantifiable.ceiling.value".into()),
            ..QueryRequest::default()
        },
    )?;
    let s_ids: Vec<&str> = sorted.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(s_ids, vec!["c-a", "c-c", "c-b"]);

    // Sorting by locatable.distance without locatable.within fails cleanly with InvalidArgument
    let err_dist = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            sort: Some("locatable.distance".into()),
            ..QueryRequest::default()
        },
    )
    .unwrap_err();
    assert_eq!(err_dist.code, ErrorCode::InvalidArgument);

    // Invalid protocol column & inverted temporal range fail with InvalidArgument
    for bad in [
        "quantifiable.nonexistent=1",
        "temporal.overlaps=2026-01-01..2025-01-01",
        "locatable.within=95.0,0.0,10km",
    ] {
        let err = run_q(
            &idx,
            &pub_scope,
            QueryRequest {
                where_clauses: vec![WhereClause::parse_expr(bad)?],
                ..QueryRequest::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "for {bad}");
    }
    Ok(())
}

fn query_ids(idx: &SqliteIndex, scope: &ReadScope, exprs: &[&str]) -> Result<Vec<String>, fes2_model::FesError> {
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
fn edge_cases_within_units_open_temporal_spokes_and_verifiable_facets() -> TestResult {
    let (_tmp, idx) = setup_m2b2_fixture()?;
    let pub_scope = ReadScope::from_kbs(["pub"]);

    // 1. locatable.within unit suffixes (m, mi, bare km) + multi-within intersection
    assert_eq!(query_ids(&idx, &pub_scope, &["locatable.within=40.7135,-74.006,100m"])?, ["c-c"]);
    assert!(query_ids(&idx, &pub_scope, &["locatable.within=40.7135,-74.006,50m"])?.is_empty());
    assert_eq!(query_ids(&idx, &pub_scope, &["locatable.within=-18.1416,179.99,3mi"])?, ["c-a"]);
    assert_eq!(query_ids(&idx, &pub_scope, &["locatable.within=-18.1416,179.99,5mi"])?, ["c-a", "c-b"]);
    assert_eq!(query_ids(&idx, &pub_scope, &["locatable.within=-18.1416,179.99,5"])?, ["c-a"]);
    let multi_within = query_ids(
        &idx,
        &pub_scope,
        &["locatable.within=-18.1416,179.99,20km", "locatable.within=-18.1416,-179.95,1000m"],
    )?;
    assert_eq!(multi_within, ["c-b"]);
    let disjoint_within = query_ids(
        &idx,
        &pub_scope,
        &["locatable.within=-18.1416,179.95,1000m", "locatable.within=40.7128,-74.006,1000m"],
    )?;
    assert!(disjoint_within.is_empty());

    // 2. Open-ended temporal overlaps (2025-01-01.. and ..2024-12-31)
    assert_eq!(query_ids(&idx, &pub_scope, &["temporal.overlaps=2025-01-01.."])?, ["c-b", "c-c"]);
    assert_eq!(query_ids(&idx, &pub_scope, &["temporal.overlaps=..2024-12-31"])?, ["c-a"]);

    // 3. synthesizing.spoke=kb:id qualified refs
    assert_eq!(query_ids(&idx, &pub_scope, &["synthesizing.spoke=pub:spoke-one"])?, ["c-a"]);
    assert!(query_ids(&idx, &pub_scope, &["synthesizing.spoke=other:spoke-one"])?.is_empty());
    assert_eq!(query_ids(&idx, &pub_scope, &["synthesizing.spoke!=pub:spoke-one"])?, ["c-b"]);

    // 4. verifiable.verdict & verifiable.as_of
    assert_eq!(query_ids(&idx, &pub_scope, &["verifiable.verdict=VERIFIED"])?, ["c-b"]);
    assert!(query_ids(&idx, &pub_scope, &["verifiable.verdict=wrong"])?.is_empty());
    assert_eq!(query_ids(&idx, &pub_scope, &["verifiable.as_of>=2025-01-01"])?, ["c-b"]);
    assert!(query_ids(&idx, &pub_scope, &["verifiable.as_of>=2025-03-01"])?.is_empty());

    // 5. group_by verifiable.state and quantifiable.unit
    let by_unit = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            entry_type: Some("contract".into()),
            group_by: Some("quantifiable.unit".into()),
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(by_unit.facets["quantifiable.unit"][0].value, "USD");
    assert_eq!(by_unit.facets["quantifiable.unit"][0].count, 2);
    assert_eq!(by_unit.facets["quantifiable.unit"][1].value, "EUR");
    assert_eq!(by_unit.facets["quantifiable.unit"][1].count, 1);

    let by_vstate = run_q(
        &idx,
        &pub_scope,
        QueryRequest {
            entry_type: Some("contract".into()),
            group_by: Some("verifiable.state".into()),
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(by_vstate.facets["verifiable.state"].len(), 2);
    assert_eq!(by_vstate.facets["verifiable.state"][0].value, "(unset)");
    assert_eq!(by_vstate.facets["verifiable.state"][0].count, 2);
    assert_eq!(by_vstate.facets["verifiable.state"][1].value, "fresh");
    assert_eq!(by_vstate.facets["verifiable.state"][1].count, 1);
    Ok(())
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

    assert_eq!(query_ids(&idx, &scope, &["quantifiable.value<0"])?, ["q-neg"]);
    assert_eq!(query_ids(&idx, &scope, &["quantifiable.value=0"])?, ["q-zero"]);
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
    assert_eq!(query_ids(&idx, &scope, &["quantifiable.value>20000000000000"])?, ["q-huge2"]);
    assert_eq!(
        query_ids(&idx, &scope, &["quantifiable.value>=10000000000000"])?,
        ["q-huge1", "q-huge2"]
    );
    assert_eq!(query_ids(&idx, &scope, &["synthesizing.spoke=shared:ext-1"])?, ["q-huge1"]);
    Ok(())
}
