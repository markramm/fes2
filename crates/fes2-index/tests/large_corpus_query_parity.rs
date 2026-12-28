use chrono::{TimeZone, Utc};
use fes2_index::{
    compute_epistemic_summary, list_entries_with_epistemic_by_types, summarize_kb_counts,
    KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, MetaKind, MetaRecord,
    QueryRequest, ReadScope, WhereClause, WhereOperator,
};
use fes2_patch::{compute_blake3_hex, create_entry_markdown, encode_meta_jsonl_line, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn write_entry(
    root: &Path,
    rel: &str,
    (id, title, entry_type): (&str, &str, &str),
    tags: &[&str],
    fields: &BTreeMap<String, serde_json::Value>,
    body: &str,
) -> TestResult {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tag_vec: Vec<String> = tags.iter().map(|s| (*s).to_owned()).collect();
    std::fs::write(
        path,
        create_entry_markdown(&NewEntrySpec {
            id,
            title,
            entry_type,
            summary: None,
            tags: &tag_vec,
            fields,
            body,
        }),
    )?;
    Ok(())
}

fn make_meta(id: &str, day: u32, kind: MetaKind, note: &str) -> Result<MetaRecord, Box<dyn Error>> {
    let ts = Utc
        .with_ymd_and_hms(2026, 4, day, 12, 0, 0)
        .single()
        .ok_or("invalid timestamp")?;
    Ok(MetaRecord {
        id: id.to_owned(),
        ts,
        author: "tester".into(),
        kind,
        target: "entry".into(),
        quote: None,
        value_hash: None,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.to_owned(),
    })
}

fn write_meta_records(kb_dir: &Path, entry_id: &str, records: &[MetaRecord]) -> TestResult {
    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let mut buf = String::new();
    for rec in records {
        buf.push_str(&encode_meta_jsonl_line(rec)?);
    }
    std::fs::write(meta_dir.join(format!("{entry_id}.jsonl")), buf)?;
    Ok(())
}

fn seed_dates_kb(kb_dir: &Path) -> Result<SqliteIndex, Box<dyn Error>> {
    std::fs::create_dir_all(kb_dir)?;
    let kb_yaml = render_init_kb_yaml("dates", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let entries: &[(&str, Option<&str>)] = &[
        ("d-prev", Some("2025-12-31")),
        ("d-year", Some("2026")),
        ("d-month", Some("2026-04")),
        ("d-apr01", Some("2026-04-01")),
        ("d-apr15", Some("2026-04-15")),
        // 2026-04-15T23:30:00-05:00 == 2026-04-16T04:30:00Z
        ("d-tz-utc16", Some("2026-04-15T23:30:00-05:00")),
        // 2026-04-16T01:00:00+03:00 == 2026-04-15T22:00:00Z
        ("d-tz-utc15", Some("2026-04-16T01:00:00+03:00")),
        ("d-undated", None),
        ("d-empty", Some("")),
        ("d-blank", Some("   ")),
    ];
    for (id, date_opt) in entries {
        let mut fields = BTreeMap::new();
        if let Some(d) = date_opt {
            fields.insert("date".into(), json!(d));
        }
        write_entry(
            kb_dir,
            &format!("{id}.md"),
            (id, id, "note"),
            &["cal"],
            &fields,
            "Date fixture.",
        )?;
    }

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "dates",
        root_dir: kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok(idx)
}

#[test]
fn date_pushdown_handles_year_month_day_rfc3339_undated_and_inverted_range() -> TestResult {
    let tmp = TempDir::new()?;
    let mut idx = seed_dates_kb(&tmp.path().join("dates"))?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["dates"]);
    let query_ids =
        |since: Option<&str>, until: Option<&str>| -> Result<Vec<String>, Box<dyn Error>> {
            let out = planner.execute_query(
                &idx,
                "lib",
                &scope,
                &QueryRequest {
                    since: since.map(str::to_owned),
                    until: until.map(str::to_owned),
                    sort: Some("id:asc".into()),
                    limit: 50,
                    ..QueryRequest::default()
                },
            )?;
            Ok(out.hits.into_iter().map(|h| h.id).collect())
        };

    // Year-only bounds exclude 2025 and all undated/empty/blank entries.
    assert_eq!(
        query_ids(Some("2026"), Some("2026"))?,
        vec![
            "d-apr01",
            "d-apr15",
            "d-month",
            "d-tz-utc15",
            "d-tz-utc16",
            "d-year"
        ]
    );
    // Month-only bounds match all April 2026 entries plus overlapping year 2026.
    assert_eq!(
        query_ids(Some("2026-04"), Some("2026-04"))?,
        vec![
            "d-apr01",
            "d-apr15",
            "d-month",
            "d-tz-utc15",
            "d-tz-utc16",
            "d-year"
        ]
    );
    // Exact day 2026-04-15 honors UTC conversion for RFC3339 offsets.
    assert_eq!(
        query_ids(Some("2026-04-15"), Some("2026-04-15"))?,
        vec!["d-apr15", "d-month", "d-tz-utc15", "d-year"]
    );
    // Exact RFC3339 with non-Z timezone offset matches UTC Apr 16 timestamp and excludes Apr 15.
    assert_eq!(
        query_ids(
            Some("2026-04-16T00:00:00-02:00"),
            Some("2026-04-16T12:00:00+00:00")
        )?,
        vec!["d-month", "d-tz-utc16", "d-year"]
    );
    // Undated/empty/blank entries are excluded by --since alone AND by --until alone.
    for id in ["d-undated", "d-empty", "d-blank"] {
        assert!(!query_ids(Some("1900-01-01"), None)?.contains(&id.to_owned()));
        assert!(!query_ids(None, Some("2099-12-31"))?.contains(&id.to_owned()));
    }

    // Inverted range (--since > --until) on day-granularity entries returns zero hits.
    let day_kb = tmp.path().join("days_only");
    std::fs::create_dir_all(&day_kb)?;
    let day_yaml = render_init_kb_yaml("days", InitTemplate::Notes);
    std::fs::write(day_kb.join("kb.yaml"), &day_yaml)?;
    let day_schema = KbSchema::parse_yaml(&day_yaml)?;
    for (id, d) in [
        ("e1", "2026-03-01"),
        ("e2", "2026-05-01"),
        ("e3", "2026-07-01"),
    ] {
        let mut f = BTreeMap::new();
        f.insert("date".into(), json!(d));
        write_entry(
            &day_kb,
            &format!("{id}.md"),
            (id, id, "note"),
            &[],
            &f,
            "Day.",
        )?;
    }
    idx.sync_kb(&KbDiskSource {
        kb_name: "days",
        root_dir: &day_kb,
        schema: &day_schema,
        schema_raw: &day_yaml,
    })?;
    let inverted = planner.execute_query(
        &idx,
        "lib",
        &ReadScope::from_kbs(["days"]),
        &QueryRequest {
            since: Some("2026-06-01".into()),
            until: Some("2026-04-01".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(inverted.total, 0);
    Ok(())
}

fn seed_wildcard_kb(kb_dir: &Path) -> Result<SqliteIndex, Box<dyn Error>> {
    std::fs::create_dir_all(kb_dir)?;
    let kb_yaml = render_init_kb_yaml("wild", InitTemplate::Notes);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let mut f_lit = BTreeMap::new();
    f_lit.insert("code".into(), json!(r"50%_\\literal"));
    write_entry(
        kb_dir,
        "sub/mod_a.md",
        ("mod_a", r"Title 100% _ \ exact", "note"),
        &["100%off", "a_b", r"win\path"],
        &f_lit,
        "Target with metacharacters.",
    )?;

    let mut f_other = BTreeMap::new();
    f_other.insert("code".into(), json!(r"50xx\\literal"));
    write_entry(
        kb_dir,
        "sub/modxa.md",
        ("modxa", r"Title 100xyz x \ exact", "note"),
        &["100xyzoff", "axb", "winxpath", "winpath"],
        &f_other,
        "Unrelated decoy entry linking [[sub/modxa]].",
    )?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "wild",
        root_dir: kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok(idx)
}

#[test]
fn sql_like_and_filter_pushdown_escape_percent_underscore_and_backslash() -> TestResult {
    let tmp = TempDir::new()?;
    let idx = seed_wildcard_kb(&tmp.path().join("wild"))?;
    let planner = QueryPlanner::default();
    let scope = ReadScope::from_kbs(["wild"]);

    // Rescue LIKE queries escape `\`, `%`, and `_`.
    let bs_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            text: Some(r"win\path".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(bs_out.tag_matches, vec![r"win\path"]);

    let pct_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            text: Some("100%off".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(pct_out.tag_matches, vec!["100%off"]);

    let id_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            text: Some("mod_a".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(id_out.identifier_matches, vec!["wild:mod_a"]);

    // Exact --tag and --where pushdowns on fields and builtin title match only literals.
    for tag in ["100%off", "a_b", r"win\path"] {
        let out = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                tag: Some(tag.into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        assert_eq!(out.total, 1, "expected 1 hit for literal tag {tag}");
        assert_eq!(out.hits[0].id, "mod_a");
    }

    let where_out = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            where_clauses: vec![
                WhereClause {
                    target: "code".into(),
                    op: WhereOperator::Eq,
                    value: r"50%_\\literal".into(),
                },
                WhereClause {
                    target: "title".into(),
                    op: WhereOperator::Eq,
                    value: r"Title 100% _ \ exact".into(),
                },
            ],
            limit: 10,
            ..QueryRequest::default()
        },
    )?;
    assert_eq!(where_out.total, 1);
    assert_eq!(where_out.hits[0].id, "mod_a");

    // Wikilink suffix LIKE matching in incoming_links_in_scope escapes `_` in entry IDs.
    let incoming = idx.incoming_links_in_scope("wild", "mod_a", &scope)?;
    assert!(
        incoming.is_empty(),
        "wikilink [[sub/modxa]] must not falsely match mod_a: {incoming:?}"
    );
    Ok(())
}

fn seed_epistemic_parity_meta(kb_dir: &Path) -> TestResult {
    let c_open = make_meta("m-r1", 1, MetaKind::Challenge, "Initial challenge")?;
    let mut c_res = make_meta("m-r2", 2, MetaKind::Challenge, "Resolved")?;
    c_res.resolved = true;
    c_res.supersedes = Some("m-r1".into());
    write_meta_records(kb_dir, "ep-resolved-chal", &[c_open, c_res])?;

    let mut sw = make_meta("m-sw", 3, MetaKind::Sweep, "Corroborates")?;
    sw.verdict = Some("corroborates".into());
    write_meta_records(kb_dir, "ep-supported-sweep", &[sw])?;

    let mut v_fresh = make_meta("m-vf", 4, MetaKind::Verification, "Confirmed quote")?;
    v_fresh.target = "block:^a1".into();
    v_fresh.value_hash = Some(compute_blake3_hex(b"Verified quote paragraph."));
    v_fresh.verdict = Some("verified".into());
    v_fresh.source_ref = Some("https://example.org/fresh".into());
    write_meta_records(kb_dir, "ep-verified-anchor", &[v_fresh])?;

    let mut v_stale = make_meta("m-vs", 5, MetaKind::Verification, "Outdated hash")?;
    v_stale.target = "block:^a2".into();
    v_stale.value_hash = Some(compute_blake3_hex(b"Original unedited text."));
    v_stale.verdict = Some("verified".into());
    v_stale.source_ref = Some("https://example.org/stale".into());
    write_meta_records(kb_dir, "ep-stale-anchor", &[v_stale])?;

    let ch = make_meta("m-ch", 6, MetaKind::Challenge, "Disputed claim")?;
    write_meta_records(kb_dir, "ep-contested-chal", &[ch])?;

    let mut tomb = make_meta("m-tomb", 7, MetaKind::WorkLog, "Deleted entry tombstone")?;
    tomb.verdict = Some("deleted".into());
    tomb.data.insert("event".into(), json!("deleted"));
    tomb.data.insert("tombstone".into(), json!(true));
    write_meta_records(kb_dir, "ep-deleted-tomb", &[tomb])?;
    Ok(())
}

fn seed_epistemic_parity_kb(kb_dir: &Path) -> Result<(SqliteIndex, usize), Box<dyn Error>> {
    std::fs::create_dir_all(kb_dir)?;
    let kb_yaml = render_init_kb_yaml("ep", InitTemplate::Research);
    std::fs::write(kb_dir.join("kb.yaml"), &kb_yaml)?;
    let schema = KbSchema::parse_yaml(&kb_yaml)?;

    let empty = BTreeMap::new();
    let cases: &[(&str, BTreeMap<String, serde_json::Value>, &str)] = &[
        ("ep-unverified", empty.clone(), "Plain unverified body."),
        ("ep-resolved-chal", empty.clone(), "Challenge was resolved."),
        (
            "ep-supported-status",
            BTreeMap::from([("status".into(), json!("supported"))]),
            "Supported via status.",
        ),
        (
            "ep-supported-sweep",
            empty.clone(),
            "Corroborated via sweep.",
        ),
        ("ep-supported-edge", empty.clone(), "Supported via edge."),
        (
            "ep-supporter",
            BTreeMap::from([("supports".into(), json!(["ep-supported-edge"]))]),
            "Provides support edge.",
        ),
        (
            "ep-verified-anchor",
            empty.clone(),
            "Verified quote paragraph. ^a1\n",
        ),
        (
            "ep-stale-anchor",
            empty.clone(),
            "Edited quote paragraph. ^a2\n",
        ),
        ("ep-contested-chal", empty.clone(), "Has open challenge."),
        ("ep-contested-edge", empty.clone(), "Contradicted via edge."),
        (
            "ep-contradictor",
            BTreeMap::from([("contradicts".into(), json!(["ep-contested-edge"]))]),
            "Contradicts target.",
        ),
        (
            "ep-refuted-status",
            BTreeMap::from([("status".into(), json!("refuted"))]),
            "Refuted premise.",
        ),
        (
            "ep-retracted-status",
            BTreeMap::from([("status".into(), json!("retracted"))]),
            "Retracted premise.",
        ),
        (
            "ep-comp-refuted",
            BTreeMap::from([("depends_on".into(), json!(["ep-refuted-status"]))]),
            "Depends on refuted.",
        ),
        (
            "ep-comp-contested",
            BTreeMap::from([("depends_on".into(), json!(["ep-contested-edge"]))]),
            "Depends on contested.",
        ),
        (
            "ep-comp-stale",
            BTreeMap::from([("depends_on".into(), json!(["ep-stale-anchor"]))]),
            "Depends on stale.",
        ),
        (
            "ep-comp-tombstone",
            BTreeMap::from([("depends_on".into(), json!(["ep-deleted-tomb"]))]),
            "Depends on deleted tombstoned entry.",
        ),
        (
            "ep-comp-2hop",
            BTreeMap::from([("depends_on".into(), json!(["ep-comp-tombstone"]))]),
            "2-hop compromised.",
        ),
    ];
    for (id, fields, body) in cases {
        write_entry(
            kb_dir,
            &format!("{id}.md"),
            (id, id, "claim"),
            &[],
            fields,
            body,
        )?;
    }
    seed_epistemic_parity_meta(kb_dir)?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "ep",
        root_dir: kb_dir,
        schema: &schema,
        schema_raw: &kb_yaml,
    })?;
    Ok((idx, cases.len()))
}

#[test]
fn sql_epistemic_cte_matches_rust_summary_across_all_states_and_tombstones() -> TestResult {
    let tmp = TempDir::new()?;
    let (idx, total_cases) = seed_epistemic_parity_kb(&tmp.path().join("ep"))?;

    let scope = ReadScope::from_kbs(["ep"]);

    // 1. Verify Rust compute_epistemic_summary matches list_entries_with_epistemic_by_types (SQL CTE)
    let sql_rows = list_entries_with_epistemic_by_types(&idx, "ep", &["claim".into()], &scope)?;
    assert_eq!(sql_rows.len(), total_cases);
    let mut expected_counts: BTreeMap<String, usize> = BTreeMap::new();
    for row in &sql_rows {
        let rust_state = compute_epistemic_summary(&idx, "ep", &row.id, &scope)?.state;
        assert_eq!(
            row.epistemic_state, rust_state,
            "SQL CTE vs Rust parity mismatch for {}",
            row.id
        );
        *expected_counts
            .entry(rust_state.as_str().to_owned())
            .or_insert(0) += 1;
    }

    // 2. Verify summarize_kb_counts matches expected counts (and excludes tombstoned deleted entry).
    let counts = summarize_kb_counts(&idx, "ep", &scope)?;
    assert_eq!(counts.total_entries, total_cases);
    assert_eq!(counts.epistemic_counts, expected_counts);

    // 3. Verify QueryPlanner epistemic_filter pushdown and group_by="epistemic" facets match parity.
    let planner = QueryPlanner::default();
    for state in [
        EpistemicState::Unverified,
        EpistemicState::Supported,
        EpistemicState::Verified,
        EpistemicState::Stale,
        EpistemicState::Compromised,
        EpistemicState::Contested,
        EpistemicState::Refuted,
    ] {
        let out = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                epistemic_filter: Some(state),
                limit: 50,
                ..QueryRequest::default()
            },
        )?;
        let expected_n = expected_counts.get(state.as_str()).copied().unwrap_or(0);
        assert_eq!(out.total, expected_n, "count mismatch for {state:?}");
        for hit in &out.hits {
            assert_eq!(hit.epistemic_state, state);
        }
    }

    let faceted = planner.execute_query(
        &idx,
        "lib",
        &scope,
        &QueryRequest {
            group_by: Some("epistemic".into()),
            limit: 50,
            ..QueryRequest::default()
        },
    )?;
    let facet_map: BTreeMap<String, usize> = faceted
        .facets
        .get("epistemic")
        .ok_or("missing epistemic facet")?
        .iter()
        .map(|b| (b.value.clone(), b.count))
        .collect();
    assert_eq!(facet_map, expected_counts);
    Ok(())
}
