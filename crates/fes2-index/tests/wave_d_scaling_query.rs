use chrono::Utc;
use fes2_index::{compute_epistemic_summary, KbDiskSource, QueryPlanner, SqliteIndex};
use fes2_model::{
    render_init_kb_yaml, EntryId, EpistemicState, InitTemplate, KbSchema, MetaAnchorTarget,
    MetaKind, MetaRecord, PatchOp, QueryRequest, ReadScope, WhereClause,
};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, create_entry_markdown, encode_meta_jsonl_line,
    parse_entry, NewEntrySpec,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const QUANT_KB_YAML: &str = r#"version: 2
name: fin
relations:
  depends_on: { inverse: blocks, topology: dag, epistemic_role: depends_on }
  supports: { inverse: supported_by, epistemic_role: supports }
  contradicts: { inverse: contradicted_by, epistemic_role: contradicts }
types:
  contract:
    protocols:
      quantifiable:
        entries:
          - { slot: ceiling, value: ceiling_amt, unit: currency, kind: ceiling, summable: true }
          - { slot: ceiling_bonus, value: bonus_amt, unit: currency, kind: ceiling, summable: true }
          - { slot: obligated, value: obligated_amt, unit: currency, kind: obligated, summable: true }
          - { slot: rate, value: hourly_rate, unit: currency, kind: per_hour, summable: false }
    fields:
      status: { type: text }
      date: { type: text }
      currency: { type: text }
      ceiling_amt: { type: number }
      bonus_amt: { type: number }
      obligated_amt: { type: number }
      hourly_rate: { type: number }
      depends_on: { type: ref_list }
"#;

fn append_verif(root: &Path, eid: &str, rec_id: &str, target: &str, vhash: String) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let parsed_id = EntryId::parse_lenient(eid)?;
    let rec = MetaRecord {
        id: rec_id.to_owned(),
        ts: Utc::now(),
        author: "auditor".to_owned(),
        kind: MetaKind::Verification,
        target: target.to_owned(),
        quote: None,
        value_hash: Some(vhash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://procurement.gov/doc".to_owned()),
        scope: None,
        verdict: Some("verified".to_owned()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Verified anchor.".to_owned(),
    };
    let line = encode_meta_jsonl_line(&rec)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(meta_dir.join(parsed_id.encoded_meta_filename()))?;
    f.write_all(line.as_bytes())?;
    Ok(())
}

fn write_contract_fixture(root: &Path, prefix: &str, count: usize) -> TestResult {
    for i in 0..count {
        let id = format!("{prefix}-{i:03}");
        let status = if i % 3 == 0 { "open" } else { "settled" };
        let currency = if i % 4 == 0 { "EUR" } else { "USD" };
        let mut fields = BTreeMap::from([
            ("status".to_owned(), json!(status)),
            (
                "date".to_owned(),
                json!(format!("2026-01-{:02}", (i % 28) + 1)),
            ),
            ("currency".to_owned(), json!(currency)),
            (
                "ceiling_amt".to_owned(),
                json!((i as f64) * 1250.25 - 500.0),
            ),
            ("hourly_rate".to_owned(), json!(175.0)),
        ]);
        if i % 2 == 0 {
            fields.insert("obligated_amt".to_owned(), json!((i as f64) * 400.5));
        }
        let tag = if i % 5 == 0 { "priority" } else { "routine" };
        let md = create_entry_markdown(&NewEntrySpec {
            id: &id,
            title: &format!("Contract {prefix} #{i:03}"),
            entry_type: "contract",
            summary: Some("Procurement contract"),
            tags: &[tag.to_owned()],
            fields: &fields,
            body: &format!("Statement of work for {id}. ^sow"),
        });
        std::fs::write(root.join(format!("{id}.md")), &md)?;
        if i % 7 == 0 {
            let parsed = parse_entry(&md)?;
            let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::Entry, None)?;
            append_verif(root, &id, "v-1", "entry", vhash)?;
        }
    }
    Ok(())
}

fn setup_quant_index(tmp: &TempDir) -> Result<SqliteIndex, Box<dyn std::error::Error>> {
    let (dir_a, dir_b, dir_sec) = (
        tmp.path().join("alpha"),
        tmp.path().join("beta"),
        tmp.path().join("secret"),
    );
    for (dir, name, n) in [
        (&dir_a, "alpha", 45usize),
        (&dir_b, "beta", 35),
        (&dir_sec, "secret", 20),
    ] {
        std::fs::create_dir_all(dir)?;
        std::fs::write(
            dir.join("kb.yaml"),
            QUANT_KB_YAML.replace("name: fin", &format!("name: {name}")),
        )?;
        write_contract_fixture(dir, name, n)?;
    }
    // Colliding ID (`alpha:same-id` + `beta:same-id`) with 2 summable slots sharing `(USD, ceiling)` (`count > entry_count`)
    // plus mixed-sign multi-billion micros and negative `i64::MIN`-clamping values.
    for (dir, base, bonus) in [
        (&dir_a, 4_250.75_f64, -1_500.50_f64),
        (&dir_b, -2_750.25_f64, 900.125_f64),
    ] {
        let fields = BTreeMap::from([
            ("status".to_owned(), json!("open")),
            ("currency".to_owned(), json!("CAD")),
            ("ceiling_amt".to_owned(), json!(base)),
            ("bonus_amt".to_owned(), json!(bonus)),
        ]);
        std::fs::write(
            dir.join("same-id.md"),
            create_entry_markdown(&NewEntrySpec {
                id: "same-id",
                title: "Colliding Same ID",
                entry_type: "contract",
                summary: None,
                tags: &["collision".to_owned()],
                fields: &fields,
                body: "Multi-slot colliding ID contract.",
            }),
        )?;
    }
    for (idx_h, cur, val) in [
        (0, "JPY", 15_000_000_000_000.0_f64),
        (1, "JPY", 25_000_000_000_000.0_f64),
        (2, "CHF", -15_000_000_000_000.0_f64),
        (3, "CHF", -25_000_000_000_000.0_f64),
    ] {
        let id = format!("huge-{idx_h}");
        let fields = BTreeMap::from([
            ("status".to_owned(), json!("open")),
            ("currency".to_owned(), json!(cur)),
            ("ceiling_amt".to_owned(), json!(val)),
        ]);
        std::fs::write(
            dir_a.join(format!("{id}.md")),
            create_entry_markdown(&NewEntrySpec {
                id: &id,
                title: &id,
                entry_type: "contract",
                summary: None,
                tags: &["huge".to_owned()],
                fields: &fields,
                body: "Large value contract.",
            }),
        )?;
    }
    let mut idx = SqliteIndex::open_in_memory()?;
    for (dir, name) in [(&dir_a, "alpha"), (&dir_b, "beta"), (&dir_sec, "secret")] {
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
fn wave_d_scaling_fast_paged_query_matches_full_scan_quantity_aggregations() -> TestResult {
    let tmp = TempDir::new()?;
    let idx = setup_quant_index(&tmp)?;
    let pub_scope = ReadScope::from_kbs(["alpha", "beta"]);
    let planner = QueryPlanner::default();

    let cases = vec![
        QueryRequest {
            limit: 5,
            offset: 0,
            sort: Some("id:asc".to_owned()),
            include_fields: true,
            ..QueryRequest::default()
        },
        QueryRequest {
            limit: 7,
            offset: 12,
            sort: Some("date:desc".to_owned()),
            where_clauses: vec![WhereClause::parse_expr("status=open")?],
            ..QueryRequest::default()
        },
        QueryRequest {
            limit: 4,
            offset: 200,
            sort: Some("title:asc".to_owned()),
            where_clauses: vec![WhereClause::parse_expr("quantifiable.ceiling.value>=1000")?],
            ..QueryRequest::default()
        },
        QueryRequest {
            limit: 5,
            epistemic_filter: Some(EpistemicState::Verified),
            where_clauses: vec![
                WhereClause::parse_expr("quantifiable.ceiling.value>=0")?,
                WhereClause::parse_expr("financial.unit=USD")?,
            ],
            ..QueryRequest::default()
        },
        QueryRequest {
            limit: 5,
            facets_only: true,
            where_clauses: vec![WhereClause::parse_expr("financial.unit=CAD")?],
            ..QueryRequest::default()
        },
        QueryRequest {
            limit: 10,
            where_clauses: vec![WhereClause::parse_expr("status=no-such-status")?],
            ..QueryRequest::default()
        },
    ];

    for fast_req in cases {
        let mut full_scan_req = fast_req.clone();
        full_scan_req.group_by = Some("type".to_owned());

        let fast_out = planner.execute_query(&idx, "lib", &pub_scope, &fast_req)?;
        let full_out = planner.execute_query(&idx, "lib", &pub_scope, &full_scan_req)?;

        assert_eq!(fast_out.total, full_out.total);
        assert_eq!(fast_out.aggregations, full_out.aggregations);
        assert_eq!(fast_out.truncated_by, full_out.truncated_by);
        if fast_req.facets_only {
            assert!(fast_out.hits.is_empty());
            let cad = &fast_out.aggregations["CAD:ceiling"];
            assert_eq!(cad.entry_count, 2);
            assert_eq!(cad.count, 4);
        }
        assert!(!fast_out.aggregations.contains_key("USD:per_hour"));
        let fast_refs: Vec<&str> = fast_out.hits.iter().map(|h| h.entry_ref.as_str()).collect();
        let full_refs: Vec<&str> = full_out.hits.iter().map(|h| h.entry_ref.as_str()).collect();
        assert_eq!(fast_refs, full_refs);
        for (fh, rh) in fast_out.hits.iter().zip(full_out.hits.iter()) {
            assert_eq!(fh.epistemic_state, rh.epistemic_state);
            assert_eq!(fh.fields, rh.fields);
        }
    }
    Ok(())
}

fn write_claim_file(
    dir: &Path,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) -> TestResult {
    let md = create_entry_markdown(&NewEntrySpec {
        id,
        title: id,
        entry_type: "claim",
        summary: None,
        tags: &[],
        fields: &fields,
        body,
    });
    std::fs::write(dir.join(format!("{id}.md")), md)?;
    Ok(())
}

fn populate_epistemic_graph(pub_dir: &Path, sec_dir: &Path) -> TestResult {
    write_claim_file(
        sec_dir,
        "sec-refuted",
        BTreeMap::from([("status".into(), json!("refuted"))]),
        "Refuted secret premise.",
    )?;
    write_claim_file(
        sec_dir,
        "sec-broken-hop",
        BTreeMap::from([(
            "depends_on".into(),
            json!(["sec:missing-secret", "pub:missing-shared"]),
        )]),
        "Depends on missing entries across restricted boundary.",
    )?;
    write_claim_file(
        sec_dir,
        "sec-contra",
        BTreeMap::from([
            ("contradicts".into(), json!(["pub:p-sec-contra-only"])),
            ("supports".into(), json!(["pub:p-sec-support-only"])),
        ]),
        "Out-of-scope signal.",
    )?;

    for (id, fields, body) in [
        (
            "p-refuted",
            BTreeMap::from([("status".into(), json!("retracted"))]),
            "Retracted.",
        ),
        ("p-supported", BTreeMap::new(), "Supported target."),
        (
            "p-supporter",
            BTreeMap::from([("supports".into(), json!(["p-supported"]))]),
            "Supporter.",
        ),
        ("p-contested", BTreeMap::new(), "Contested target."),
        (
            "p-contradictor",
            BTreeMap::from([("contradicts".into(), json!(["p-contested"]))]),
            "Contra.",
        ),
        (
            "p-sec-contra-only",
            BTreeMap::new(),
            "Only contradicted from sec.",
        ),
        (
            "p-sec-support-only",
            BTreeMap::new(),
            "Only supported from sec.",
        ),
        (
            "p-comp-via-sec-refuted",
            BTreeMap::from([("depends_on".into(), json!(["sec:sec-refuted"]))]),
            "Tainted.",
        ),
        (
            "p-comp-vis-missing",
            BTreeMap::from([("depends_on".into(), json!(["missing-shared"]))]),
            "Broken vis.",
        ),
        (
            "p-clean-via-sec-broken",
            BTreeMap::from([("depends_on".into(), json!(["sec:sec-broken-hop"]))]),
            "No leak.",
        ),
        (
            "p-diamond-both-paths",
            BTreeMap::from([(
                "depends_on".into(),
                json!(["sec:sec-broken-hop", "missing-shared"]),
            )]),
            "Reaches missing-shared via both restricted and visible paths.",
        ),
        ("p-verified", BTreeMap::new(), "Verified claim. ^b1"),
        ("p-stale", BTreeMap::new(), "Initial text. ^b1"),
    ] {
        write_claim_file(pub_dir, id, fields, body)?;
    }

    for (id, rec_id) in [("p-verified", "v1"), ("p-stale", "v2")] {
        let raw = std::fs::read_to_string(pub_dir.join(format!("{id}.md")))?;
        let parsed = parse_entry(&raw)?;
        let vhash = compute_target_hash(&parsed, &MetaAnchorTarget::parse("block:^b1")?, None)?;
        append_verif(pub_dir, id, rec_id, "block:^b1", vhash)?;
    }
    let s_raw = std::fs::read_to_string(pub_dir.join("p-stale.md"))?;
    let drifted = apply_patch_ops(
        &s_raw,
        &[PatchOp::ReplaceBlock {
            block_id: "b1".to_owned(),
            content: "Modified text.".to_owned(),
        }],
    )?;
    std::fs::write(pub_dir.join("p-stale.md"), drifted.content)?;
    // Add 155 extra plain entries so page hydration crosses `PAIR_BATCH_SIZE = 150`.
    for i in 0..155usize {
        write_claim_file(pub_dir, &format!("p-bulk-{i:03}"), BTreeMap::new(), "Bulk.")?;
    }
    Ok(())
}

#[test]
fn wave_d_scaling_batched_page_epistemic_hydration_preserves_scope_redaction() -> TestResult {
    let tmp = TempDir::new()?;
    let (pub_dir, sec_dir) = (tmp.path().join("pub"), tmp.path().join("sec"));
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;
    let pub_yaml = render_init_kb_yaml("pub", InitTemplate::Notes);
    let sec_yaml = render_init_kb_yaml("sec", InitTemplate::Notes);
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;
    populate_epistemic_graph(&pub_dir, &sec_dir)?;

    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.set_known_library_kbs(["pub", "sec"]);
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub",
        root_dir: &pub_dir,
        schema: &pub_schema,
        schema_raw: &pub_yaml,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "sec",
        root_dir: &sec_dir,
        schema: &sec_schema,
        schema_raw: &sec_yaml,
    })?;

    let pub_only_scope = ReadScope::from_kbs(["pub"]);
    let full_scope = ReadScope::from_kbs(["pub", "sec"]);
    for scope in [&pub_only_scope, &full_scope] {
        let out = QueryPlanner::default().execute_query(
            &idx,
            "lib",
            scope,
            &QueryRequest {
                kbs: vec!["pub".to_owned()],
                limit: 200,
                sort: Some("id:asc".to_owned()),
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(out.hits.len(), 168);
        for hit in &out.hits {
            let expected = compute_epistemic_summary(&idx, &hit.kb, &hit.id, scope)?.state;
            assert_eq!(hit.epistemic_state, expected, "id={}", hit.id);
        }
    }
    assert_eq!(
        compute_epistemic_summary(&idx, "pub", "p-clean-via-sec-broken", &pub_only_scope)?.state,
        EpistemicState::Unverified
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "pub", "p-diamond-both-paths", &pub_only_scope)?.state,
        EpistemicState::Compromised
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "pub", "p-comp-vis-missing", &pub_only_scope)?.state,
        EpistemicState::Compromised
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "pub", "p-comp-via-sec-refuted", &pub_only_scope)?.state,
        EpistemicState::Compromised
    );
    Ok(())
}
