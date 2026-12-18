use fes2_index::epistemic::REDACTED_KB;
use fes2_index::{
    compute_epistemic_summary, list_entries_with_epistemic_by_types, summarize_kb_counts,
    KbDiskSource, QueryPlanner, SqliteIndex,
};
use fes2_model::{
    render_init_kb_yaml, EpistemicState, InitTemplate, KbSchema, QueryRequest, ReadScope,
};
use fes2_patch::{create_entry_markdown, NewEntrySpec};
use serde_json::json;
use std::collections::BTreeMap;
use std::error::Error;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

struct GeoSiteSpec<'a> {
    id: &'a str,
    date: Option<&'a str>,
    coords: Option<(f64, f64)>,
}

fn write_claim(
    dir: &Path,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> std::io::Result<()> {
    write_doc(dir, &format!("{id}.md"), id, "claim", fields, "Body.")
}

fn write_doc(
    dir: &Path,
    filename: &str,
    id: &str,
    entry_type: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) -> std::io::Result<()> {
    let path = dir.join(filename);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(
        path,
        create_entry_markdown(&NewEntrySpec {
            id,
            title: id,
            entry_type,
            summary: None,
            tags: &[],
            fields: &fields,
            body,
        }),
    )
}

fn seed_parity_entries(pub_dir: &Path, sec_dir: &Path) -> std::io::Result<()> {
    let dep = |t: &[&str]| BTreeMap::from([("depends_on".into(), json!(t))]);
    let con = |t: &[&str]| BTreeMap::from([("contradicts".into(), json!(t))]);

    // 1. Cycle back to root through restricted KB, with out-of-scope contradiction on root.
    write_claim(pub_dir, "cyc-root", dep(&["sec_kb:cyc-bridge"]))?;
    write_claim(sec_dir, "cyc-bridge", dep(&["pub_kb:cyc-root"]))?;
    write_claim(sec_dir, "contra-root", con(&["pub_kb:cyc-root"]))?;

    // 2. Diamonds (short restricted + long visible, and direct visible + restricted)
    //    to a visible node contradicted only out-of-scope.
    write_claim(pub_dir, "dia-root", dep(&["sec_kb:dia-bridge", "m1"]))?;
    write_claim(pub_dir, "dia2-root", dep(&["dia-vis", "sec_kb:dia-bridge"]))?;
    write_claim(pub_dir, "m1", dep(&["m2"]))?;
    write_claim(pub_dir, "m2", dep(&["dia-vis"]))?;
    write_claim(pub_dir, "dia-vis", BTreeMap::new())?;
    write_claim(sec_dir, "dia-bridge", dep(&["pub_kb:dia-vis"]))?;
    write_claim(sec_dir, "contra-vis", con(&["pub_kb:dia-vis"]))?;

    // 3. Out-of-scope node contradicted out-of-scope still taints dependent in pub_kb.
    write_claim(pub_dir, "dep-sec", dep(&["sec_kb:sec-target"]))?;
    write_claim(sec_dir, "sec-target", BTreeMap::new())?;
    write_claim(sec_dir, "contra-sec", con(&["sec-target"]))?;

    // 4. Whitespace-padded status on fresh sync and legacy untrimmed row.
    write_claim(
        pub_dir,
        "padded-refuted",
        BTreeMap::from([("status".into(), json!("  refuted  "))]),
    )?;
    write_claim(pub_dir, "dep-padded", dep(&["padded-refuted"]))?;
    write_claim(pub_dir, "padded-legacy", BTreeMap::new())?;
    Ok(())
}

fn seed_parity_kbs(tmp: &Path) -> Result<SqliteIndex, Box<dyn Error>> {
    let pub_dir = tmp.join("pub_kb");
    let sec_dir = tmp.join("sec_kb");
    std::fs::create_dir_all(&pub_dir)?;
    std::fs::create_dir_all(&sec_dir)?;

    let pub_yaml = render_init_kb_yaml("pub_kb", InitTemplate::Notes);
    let sec_yaml = render_init_kb_yaml("sec_kb", InitTemplate::Notes);
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    std::fs::write(sec_dir.join("kb.yaml"), &sec_yaml)?;
    let pub_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let sec_schema = KbSchema::parse_yaml(&sec_yaml)?;
    seed_parity_entries(&pub_dir, &sec_dir)?;

    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub_kb",
        root_dir: &pub_dir,
        schema: &pub_schema,
        schema_raw: &pub_yaml,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "sec_kb",
        root_dir: &sec_dir,
        schema: &sec_schema,
        schema_raw: &sec_yaml,
    })?;

    let stored_status: Option<String> = idx.connection().query_row(
        "SELECT direct_status FROM idx_entry WHERE kb = 'pub_kb' AND id = 'padded-refuted'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(stored_status.as_deref(), Some("refuted"));

    // Simulate legacy untrimmed DB row directly in SQLite.
    idx.connection().execute(
        "UPDATE idx_entry SET direct_status = '  retracted  ' WHERE kb = 'pub_kb' AND id = 'padded-legacy'",
        [],
    )?;
    Ok(idx)
}

#[test]
fn epistemic_rust_and_sql_parity_on_cycles_diamonds_and_trimmed_status() -> TestResult {
    let tmp = TempDir::new()?;
    let idx = seed_parity_kbs(tmp.path())?;
    let pub_scope = ReadScope::from_kbs(["pub_kb"]);
    let both_scope = ReadScope::from_kbs(["pub_kb", "sec_kb"]);

    let expected_pub = BTreeMap::from([
        ("cyc-root", EpistemicState::Unverified),
        ("dia-root", EpistemicState::Unverified),
        ("dia2-root", EpistemicState::Unverified),
        ("dia-vis", EpistemicState::Unverified),
        ("m1", EpistemicState::Unverified),
        ("m2", EpistemicState::Unverified),
        ("dep-sec", EpistemicState::Compromised),
        ("padded-refuted", EpistemicState::Refuted),
        ("dep-padded", EpistemicState::Compromised),
        ("padded-legacy", EpistemicState::Refuted),
    ]);

    for (scope_label, scope, expected_map) in [
        ("pub_scope", &pub_scope, Some(&expected_pub)),
        ("both_scope", &both_scope, None),
    ] {
        let sql_rows =
            list_entries_with_epistemic_by_types(&idx, "pub_kb", &["claim".into()], scope)?;
        let mut expected_counts: BTreeMap<String, usize> = BTreeMap::new();
        for row in &sql_rows {
            let rust_ep = compute_epistemic_summary(&idx, "pub_kb", &row.id, scope)?;
            assert_eq!(
                row.epistemic_state, rust_ep.state,
                "{scope_label}: SQL vs Rust mismatch for {}",
                row.id
            );
            if let Some(exp) = expected_map {
                assert_eq!(
                    rust_ep.state,
                    exp[row.id.as_str()],
                    "{scope_label}: unexpected state for {}",
                    row.id
                );
            }
            *expected_counts
                .entry(rust_ep.state.as_str().to_owned())
                .or_insert(0) += 1;
        }
        let counts = summarize_kb_counts(&idx, "pub_kb", scope)?;
        assert_eq!(counts.epistemic_counts, expected_counts);
    }

    let dep_sec = compute_epistemic_summary(&idx, "pub_kb", "dep-sec", &pub_scope)?;
    assert_eq!(dep_sec.compromised_premises.len(), 1);
    assert_eq!(dep_sec.compromised_premises[0].kb, REDACTED_KB);
    assert_eq!(
        dep_sec.compromised_premises[0].state,
        EpistemicState::Contested
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "pub_kb", "cyc-root", &both_scope)?.state,
        EpistemicState::Contested
    );
    assert_eq!(
        compute_epistemic_summary(&idx, "pub_kb", "dia-root", &both_scope)?.state,
        EpistemicState::Compromised
    );
    Ok(())
}

fn seed_geo_dates_db(tmp: &Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let kb_dir = tmp.join("geo_dates");
    std::fs::create_dir_all(&kb_dir)?;
    let kb_yaml = concat!(
        "version: 2\n",
        "name: geo_dates\n",
        "types:\n",
        "  site:\n",
        "    protocols:\n",
        "      locatable:\n",
        "        lat: lat\n",
        "        lon: lon\n",
        "    fields:\n",
        "      date: { type: text }\n",
        "      lat: { type: number }\n",
        "      lon: { type: number }\n",
    );
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml)?;
    let schema = KbSchema::parse_yaml(kb_yaml)?;

    let sites = [
        GeoSiteSpec {
            id: "s-early",
            date: Some("2024-01-10"),
            coords: Some((37.7749, -122.4194)),
        },
        GeoSiteSpec {
            id: "s-late",
            date: Some("2026-06-15"),
            coords: None,
        },
        GeoSiteSpec {
            id: "s-empty",
            date: Some(""),
            coords: None,
        },
        GeoSiteSpec {
            id: "s-blank",
            date: Some("   "),
            coords: None,
        },
        GeoSiteSpec {
            id: "s-missing",
            date: None,
            coords: None,
        },
    ];
    for site in sites {
        let mut fields = BTreeMap::new();
        if let Some(d) = site.date {
            fields.insert("date".into(), json!(d));
        }
        if let Some((lat, lon)) = site.coords {
            fields.insert("lat".into(), json!(lat));
            fields.insert("lon".into(), json!(lon));
        }
        write_doc(
            &kb_dir,
            &format!("{}.md", site.id),
            site.id,
            "site",
            fields,
            "Common searchable landmark text.",
        )?;
    }

    let db_path = tmp.join("upgrade_300_301.db");
    let mut idx = SqliteIndex::open(&db_path)?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "geo_dates",
        root_dir: &kb_dir,
        schema: &schema,
        schema_raw: kb_yaml,
    })?;
    Ok(db_path)
}

#[test]
fn rtree_upgrade_300_to_301_backfills_and_empty_date_sorts_last() -> TestResult {
    let tmp = TempDir::new()?;
    let db_path = seed_geo_dates_db(tmp.path())?;

    // Downgrade to base user_version without idx_location_rtree.
    {
        let raw = rusqlite::Connection::open(&db_path)?;
        raw.execute_batch(&format!(
            "DROP TABLE IF EXISTS idx_location_rtree; PRAGMA user_version = {};",
            fes2_index::INDEX_SCHEMA_VERSION_BASE
        ))?;
    }

    // Reopen with RTREE support: upgrade BASE -> RTREE immediately backfills idx_location_rtree.
    let idx = SqliteIndex::open(&db_path)?;
    let scope = ReadScope::from_kbs(["geo_dates"]);
    if idx.has_rtree_support() {
        let ver: i64 = idx
            .connection()
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        assert_eq!(ver, fes2_index::INDEX_SCHEMA_VERSION);
        let rtree_cnt: i64 =
            idx.connection()
                .query_row("SELECT COUNT(*) FROM idx_location_rtree", [], |r| r.get(0))?;
        assert_eq!(rtree_cnt, 1);
    }
    let nearby = idx.query_locations_within(&scope, 37.775, -122.419, 5.0)?;
    assert_eq!(nearby.len(), 1);
    assert_eq!(nearby[0].1, "s-early");

    let planner = QueryPlanner::default();
    for text_opt in [None, Some("landmark".to_owned())] {
        let asc = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: text_opt.clone(),
                sort: Some("date:asc".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        let asc_ids: Vec<&str> = asc.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            asc_ids,
            vec!["s-early", "s-late", "s-blank", "s-empty", "s-missing"],
            "date:asc mismatch for text={text_opt:?}"
        );

        let desc = planner.execute_query(
            &idx,
            "lib",
            &scope,
            &QueryRequest {
                text: text_opt.clone(),
                sort: Some("date:desc".into()),
                limit: 10,
                ..QueryRequest::default()
            },
        )?;
        let desc_ids: Vec<&str> = desc.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(
            desc_ids,
            vec!["s-late", "s-early", "s-blank", "s-empty", "s-missing"],
            "date:desc mismatch for text={text_opt:?}"
        );
    }
    Ok(())
}
