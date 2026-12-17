use chrono::Utc;
use fes2_index::{canonical_index_dump, compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    EntryId, EpistemicState, ErrorCode, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, ReadScope,
};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry};
use fes2_protocols::parse_temporal_bounds;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn append_meta(root: &Path, eid: &str, rec: &MetaRecord) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse_lenient(eid)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(meta_dir.join(id.encoded_meta_filename()))?;
    f.write_all(encode_meta_jsonl_line(rec)?.as_bytes())?;
    Ok(())
}

fn edge_kb_yaml(name: &str, extra_note_field: bool) -> String {
    let note_fields = if extra_note_field {
        "\n      extra_tag: { type: text }"
    } else {
        " {}"
    };
    format!(
        r#"version: 2
name: {name}
relations:
  depends_on: {{ inverse: depended_on_by, epistemic_role: depends_on }}
  supports: {{ inverse: supported_by, epistemic_role: supports }}
types:
  note:
    fields:{note_fields}
  contract_q:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      locatable: {{ lat: lat, lon: lon, address: address, country: country }}
      quantifiable:
        entries:
          - {{ slot: ceiling, value: amount_usd, unit: USD, kind: ceiling }}
          - {{ slot: rate, value: per_diem_usd, unit: USD, kind: per_diem }}
      identifiable: {{ schemes: {{ piid: piid }} }}
      synthesizing: {{ spokes: sources }}
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      lat: {{ type: number }}
      lon: {{ type: number }}
      address: {{ type: text }}
      country: {{ type: text }}
      amount_usd: {{ type: number }}
      per_diem_usd: {{ type: number }}
      piid: {{ type: text }}
      sources: {{ type: ref_list }}
  contract_f:
    protocols:
      financial:
        entries:
          - {{ slot: ceiling, value: amount_usd, unit: USD, kind: ceiling }}
          - {{ slot: rate, value: per_diem_usd, unit: USD, kind: per_diem }}
    fields:
      amount_usd: {{ type: number }}
      per_diem_usd: {{ type: number }}
"#
    )
}

fn seed_financial_alias_kb(root: &Path, yaml: &str) -> TestResult {
    std::fs::create_dir_all(root)?;
    std::fs::write(root.join("kb.yaml"), yaml)?;
    std::fs::write(
        root.join("cq-1.md"),
        "---\nid: cq-1\ntitle: Quantifiable Contract\ntype: contract_q\namount_usd: 4200.5\nper_diem_usd: 150.0\n---\n\nBody.\n",
    )?;
    std::fs::write(
        root.join("cf-1.md"),
        "---\nid: cf-1\ntitle: Financial Alias Contract\ntype: contract_f\namount_usd: 4200.5\nper_diem_usd: 150.0\n---\n\nBody.\n",
    )?;
    let note_v1 = "---\nid: n-plain\ntitle: Plain Note\ntype: note\naliases: [\"Universal Alias\", \"universal alias\"]\n---\n\nClaim version 1.\n";
    std::fs::write(root.join("n-plain.md"), note_v1)?;
    let hash_v1 = compute_target_hash(&parse_entry(note_v1)?, &MetaAnchorTarget::Entry, None)?;
    let note_v2 = note_v1.replace("Claim version 1.", "Claim version 2.");
    std::fs::write(root.join("n-plain.md"), &note_v2)?;
    let hash_v2 = compute_target_hash(&parse_entry(&note_v2)?, &MetaAnchorTarget::Entry, None)?;
    let mk = |id: &str, h: Option<String>, verdict: &str, sup: Option<&str>| MetaRecord {
        id: id.into(),
        ts: Utc::now(),
        author: "reviewer".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: h,
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("registry".into()),
        scope: None,
        verdict: Some(verdict.into()),
        resolved: false,
        supersedes: sup.map(str::to_owned),
        data: BTreeMap::from([("source_tier".into(), serde_json::json!("1A"))]),
        note: "check".into(),
    };
    append_meta(
        root,
        "n-plain",
        &mk("v-stale", Some(hash_v1), "verified", None),
    )?;
    append_meta(
        root,
        "n-plain",
        &mk("v-wrong", Some(hash_v2), "wrong", Some("v-stale")),
    )?;
    append_meta(root, "n-plain", &mk("v-unverif", None, "unconfirmed", None))?;
    Ok(())
}

#[test]
fn financial_alias_and_universal_aliases_verifications_without_opt_in() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("kb1");
    let yaml = edge_kb_yaml("kb1", false);
    seed_financial_alias_kb(&root, &yaml)?;

    let schema = KbSchema::parse_yaml(&yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "kb1",
        root_dir: &root,
        schema: &schema,
        schema_raw: &yaml,
    })?;

    let scope = ReadScope::from_kbs(["kb1"]);
    let qtys = idx.query_quantities(&scope, Some("USD"), None)?;
    assert_eq!(qtys.len(), 4);
    let q_rows: Vec<_> = qtys.iter().filter(|r| r.id == "cq-1").collect();
    let f_rows: Vec<_> = qtys.iter().filter(|r| r.id == "cf-1").collect();
    assert_eq!(q_rows.len(), 2);
    assert_eq!(f_rows.len(), 2);
    for (qr, fr) in q_rows.iter().zip(f_rows.iter()) {
        assert_eq!(qr.slot, fr.slot);
        assert_eq!(qr.value_micros, fr.value_micros);
        assert_eq!(qr.unit, fr.unit);
        assert_eq!(qr.kind, fr.kind);
        assert_eq!(qr.summable, fr.summable);
    }

    // Plain `note` without protocol opt-in projects aliases & verifications
    let aliases = idx.query_by_alias(&scope, "UNIVERSAL ALIAS")?;
    assert_eq!(aliases.len(), 1);
    assert_eq!(aliases[0].id, "n-plain");

    let stale = idx.query_verifications(&scope, Some("stale"), None)?;
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].record_id, "v-stale");
    let unverif = idx.query_verifications(&scope, Some("unverified"), None)?;
    assert_eq!(unverif.len(), 1);
    assert_eq!(unverif[0].record_id, "v-unverif");

    // Non-promoting `wrong` verdict marks entry Contested in truth-functional epistemic engine
    let summary = compute_epistemic_summary(&idx, "kb1", "n-plain", &scope)?;
    assert_eq!(summary.state, EpistemicState::Contested);
    Ok(())
}

fn seed_alpha_beta(kb_a: &Path, kb_b: &Path, yaml_a: &str, yaml_b: &str) -> TestResult {
    std::fs::create_dir_all(kb_a)?;
    std::fs::create_dir_all(kb_b)?;
    std::fs::write(kb_a.join("kb.yaml"), yaml_a)?;
    std::fs::write(kb_b.join("kb.yaml"), yaml_b)?;
    std::fs::write(
        kb_a.join("e-1.md"),
        concat!(
            "---\n",
            "id: e-1\n",
            "title: Movable Asset\n",
            "type: contract_q\n",
            "aliases: [\"old-alias\"]\n",
            "start_date: \"2020-01-01\"\n",
            "end_date: \"2020-12-31\"\n",
            "lat: 35.6762\n",
            "lon: 139.6503\n",
            "address: \"1 Old Tokyo Rd\"\n",
            "piid: \"OLD-PIID\"\n",
            "sources: [\"spoke-a\", \"spoke-b\"]\n",
            "---\n\nOriginal.\n"
        ),
    )?;
    std::fs::write(
        kb_b.join("b-1.md"),
        concat!(
            "---\n",
            "id: b-1\n",
            "title: Beta Asset\n",
            "type: contract_q\n",
            "lat: 48.8566\n",
            "lon: 2.3522\n",
            "---\n\nParis.\n"
        ),
    )?;
    Ok(())
}

#[test]
fn entry_update_replaces_rtree_temporal_hub_rows_and_schema_purge_preserves_other_kb() -> TestResult
{
    let tmp = TempDir::new()?;
    let kb_a = tmp.path().join("alpha");
    let kb_b = tmp.path().join("beta");
    let yaml_a = edge_kb_yaml("alpha", false);
    let yaml_b = edge_kb_yaml("beta", false);
    seed_alpha_beta(&kb_a, &kb_b, &yaml_a, &yaml_b)?;

    let schema_a = KbSchema::parse_yaml(&yaml_a)?;
    let schema_b = KbSchema::parse_yaml(&yaml_b)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &kb_a,
        schema: &schema_a,
        schema_raw: &yaml_a,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "beta",
        root_dir: &kb_b,
        schema: &schema_b,
        schema_raw: &yaml_b,
    })?;

    // Update e-1 with completely new coordinates, temporal bounds, spokes, identifier, alias
    std::fs::write(
        kb_a.join("e-1.md"),
        concat!(
            "---\n",
            "id: e-1\n",
            "title: Movable Asset\n",
            "type: contract_q\n",
            "aliases: [\"new-alias\"]\n",
            "start_date: \"2026-03\"\n",
            "end_date: \"2026-04\"\n",
            "lat: 51.5074\n",
            "lon: -0.1278\n",
            "address: \"10 Downing St\"\n",
            "piid: \"NEW-PIID\"\n",
            "sources: [\"spoke-c\"]\n",
            "---\n\nMoved to London.\n"
        ),
    )?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &kb_a,
        schema: &schema_a,
        schema_raw: &yaml_a,
    })?;

    assert_updated_alpha_projections(&idx)?;

    // Schema change on alpha triggers full purge_kb_protocol_rows for alpha only, keeping beta intact
    let yaml_a2 = edge_kb_yaml("alpha", true);
    let schema_a2 = KbSchema::parse_yaml(&yaml_a2)?;
    std::fs::write(kb_a.join("kb.yaml"), &yaml_a2)?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &kb_a,
        schema: &schema_a2,
        schema_raw: &yaml_a2,
    })?;
    assert_eq!(
        idx.query_locations_within(&ReadScope::from_kbs(["beta"]), 48.8566, 2.3522, 10.0)?
            .len(),
        1
    );

    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "alpha",
        root_dir: &kb_a,
        schema: &schema_a2,
        schema_raw: &yaml_a2,
    })?;
    fresh.sync_kb(&KbDiskSource {
        kb_name: "beta",
        root_dir: &kb_b,
        schema: &schema_b,
        schema_raw: &yaml_b,
    })?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);
    Ok(())
}

fn assert_updated_alpha_projections(idx: &SqliteIndex) -> TestResult {
    let scope_a = ReadScope::from_kbs(["alpha"]);
    assert!(idx
        .query_locations_within(&scope_a, 35.6762, 139.6503, 50.0)?
        .is_empty());
    assert_eq!(
        idx.query_locations_within(&scope_a, 51.5074, -0.1278, 10.0)?
            .len(),
        1
    );
    let (s20, e20, _) = parse_temporal_bounds("2020").ok_or("2020 failed")?;
    assert!(idx.query_temporal_overlaps(&scope_a, s20, e20)?.is_empty());
    let (s26, e26, _) = parse_temporal_bounds("2026-03").ok_or("2026-03 failed")?;
    assert_eq!(idx.query_temporal_overlaps(&scope_a, s26, e26)?.len(), 1);
    let spokes = idx.query_hub_spokes(&scope_a, "alpha", "e-1")?;
    assert_eq!(spokes.len(), 1);
    assert_eq!(spokes[0].spoke_id, "spoke-c");
    assert!(idx.query_by_alias(&scope_a, "old-alias")?.is_empty());
    assert!(idx
        .query_by_identifier(&scope_a, Some("piid"), "OLD-PIID")?
        .is_empty());
    let loc_cnt: i64 = idx.connection().query_row(
        "SELECT COUNT(*) FROM idx_location WHERE lat IS NOT NULL",
        [],
        |r| r.get(0),
    )?;
    let rtree_cnt: i64 =
        idx.connection()
            .query_row("SELECT COUNT(*) FROM idx_location_rtree", [], |r| r.get(0))?;
    assert_eq!((loc_cnt, rtree_cnt), (2, 2));
    Ok(())
}

#[test]
fn polar_latitude_clamping_finds_cross_longitude_sites_at_both_poles() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("polar");
    std::fs::create_dir_all(&root)?;
    let yaml = edge_kb_yaml("polar", false);
    std::fs::write(root.join("kb.yaml"), &yaml)?;

    let sites = [
        ("n-0", 89.9, 0.0),
        ("n-180", 89.9, 180.0),
        ("n-far", 88.0, 0.0),
        ("s-0", -89.9, 10.0),
        ("s-170", -89.9, -170.0),
        ("s-far", -88.0, 10.0),
    ];
    for (id, lat, lon) in sites {
        std::fs::write(
            root.join(format!("{id}.md")),
            format!(
                "---\nid: {id}\ntitle: {id}\ntype: contract_q\nlat: {lat}\nlon: {lon}\n---\n\nPolar.\n"
            ),
        )?;
    }

    let schema = KbSchema::parse_yaml(&yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "polar",
        root_dir: &root,
        schema: &schema,
        schema_raw: &yaml,
    })?;

    let scope = ReadScope::from_kbs(["polar"]);
    // At ±89.9°, opposite longitudes are ~22.24 km apart across the pole; 25 km radius must match both
    let north = idx.query_locations_within(&scope, 89.9, 0.0, 25.0)?;
    let north_ids: Vec<&str> = north.iter().map(|(_, id, _)| id.as_str()).collect();
    assert_eq!(north_ids, vec!["n-0", "n-180"]);

    let south = idx.query_locations_within(&scope, -89.9, 10.0, 25.0)?;
    let south_ids: Vec<&str> = south.iter().map(|(_, id, _)| id.as_str()).collect();
    assert_eq!(south_ids, vec!["s-0", "s-170"]);

    // Exact pole query (lat = ±90.0) works cleanly without NaN/div-by-zero
    let north_pole = idx.query_locations_within(&scope, 90.0, 45.0, 15.0)?;
    assert_eq!(north_pole.len(), 2);
    let south_pole = idx.query_locations_within(&scope, -90.0, -45.0, 15.0)?;
    assert_eq!(south_pole.len(), 2);

    // Invalid coordinates or negative radius return typed InvalidArgument error
    let err_lat = idx
        .query_locations_within(&scope, 90.1, 0.0, 10.0)
        .unwrap_err();
    assert_eq!(err_lat.code, ErrorCode::InvalidArgument);
    let err_rad = idx
        .query_locations_within(&scope, 0.0, 0.0, -1.0)
        .unwrap_err();
    assert_eq!(err_rad.code, ErrorCode::InvalidArgument);
    Ok(())
}

#[test]
fn location_spherical_perimeter_zero_radius_and_empty_temporal_guard() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("geo");
    std::fs::create_dir_all(&root)?;
    let yaml = edge_kb_yaml("geo", false);
    std::fs::write(root.join("kb.yaml"), &yaml)?;

    // (8.99, 0.0) is ~999.64 km from (0.0, 0.0), which exceeded the old 1000/111.32 (=8.983°) bbox
    std::fs::write(
        root.join("origin.md"),
        "---\nid: origin\ntitle: Origin\ntype: contract_q\nlat: 0.0\nlon: 0.0\nstart_date: \"2025-01-01\"\nend_date: \"2025-01-10\"\n---\n\nOrigin.\n",
    )?;
    std::fs::write(
        root.join("edge999.md"),
        "---\nid: edge999\ntitle: Perimeter\ntype: contract_q\nlat: 8.99\nlon: 0.0\n---\n\nEdge.\n",
    )?;

    let schema = KbSchema::parse_yaml(&yaml)?;
    let mut idx = SqliteIndex::open_in_memory()?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "geo",
        root_dir: &root,
        schema: &schema,
        schema_raw: &yaml,
    })?;

    let scope = ReadScope::from_kbs(["geo"]);
    let hits_1000 = idx.query_locations_within(&scope, 0.0, 0.0, 1000.0)?;
    let ids_1000: Vec<&str> = hits_1000.iter().map(|(_, id, _)| id.as_str()).collect();
    assert_eq!(ids_1000, vec!["origin", "edge999"]);

    let hits_zero = idx.query_locations_within(&scope, 0.0, 0.0, 0.0)?;
    let ids_zero: Vec<&str> = hits_zero.iter().map(|(_, id, _)| id.as_str()).collect();
    assert_eq!(ids_zero, vec!["origin"]);

    let (jan5, _, _) = parse_temporal_bounds("2025-01-05").ok_or("date")?;
    assert!(idx.query_temporal_overlaps(&scope, jan5, jan5)?.is_empty());
    assert!(idx
        .query_temporal_overlaps(&scope, jan5 + 100, jan5)?
        .is_empty());
    Ok(())
}
