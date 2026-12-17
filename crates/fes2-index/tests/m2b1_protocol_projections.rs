use chrono::Utc;
use fes2_index::{canonical_index_dump, KbDiskSource, SqliteIndex};
use fes2_model::{EntryId, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, ReadScope};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry};
use fes2_protocols::{normalize_address, parse_temporal_bounds};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn write_meta(root: &Path, eid: &str, rec: &MetaRecord) -> TestResult {
    let meta_dir = root.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir)?;
    let id = EntryId::parse_lenient(eid)?;
    let path = meta_dir.join(id.encoded_meta_filename());
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    f.write_all(encode_meta_jsonl_line(rec)?.as_bytes())?;
    Ok(())
}

fn proto_kb_yaml(name: &str) -> String {
    format!(
        r#"version: 2
name: {name}
relations:
  depends_on: {{ inverse: depended_on_by, epistemic_role: depends_on }}
  supports: {{ inverse: supported_by, epistemic_role: supports }}
types:
  contract:
    protocols:
      temporal: {{ start: start_date, end: end_date }}
      locatable: {{ lat: lat, lon: lon, address: address, country: country, code: fips }}
      quantifiable:
        entries:
          - {{ slot: ceiling, value: amount_usd, unit: USD, kind: ceiling }}
          - {{ slot: rate, value: per_diem_usd, unit: USD, kind: per_diem }}
      identifiable:
        schemes: {{ piid: piid, ein: ein }}
    fields:
      start_date: {{ type: text }}
      end_date: {{ type: text }}
      lat: {{ type: number }}
      lon: {{ type: number }}
      address: {{ type: text }}
      country: {{ type: text }}
      fips: {{ type: text }}
      amount_usd: {{ type: number }}
      per_diem_usd: {{ type: number }}
      piid: {{ type: text }}
      ein: {{ type: text }}
  region_brief:
    protocols:
      locatable: {{ country: country, code: fips }}
      financial: {{ value: allocation, unit: USD, kind: obligated }}
      synthesizing: {{ spokes: sources }}
    fields:
      country: {{ type: text }}
      fips: {{ type: text }}
      allocation: {{ type: number }}
      sources: {{ type: ref_list }}
"#
    )
}

fn seed_primary_kb(root: &Path, yaml: &str) -> TestResult {
    std::fs::create_dir_all(root)?;
    std::fs::write(root.join("kb.yaml"), yaml)?;
    let c1_md = concat!(
        "---\n",
        "id: c-open\n",
        "title: Active Antimeridian Contract\n",
        "type: contract\n",
        "aliases: [\"Pacific Facility\", \"pac-fac\"]\n",
        "start_date: \"2025-02\"\n",
        "lat: 10.0\n",
        "lon: 179.95\n",
        "address: \"  100 Main St., \"\n",
        "country: US\n",
        "amount_usd: 1250000.50\n",
        "per_diem_usd: 145.25\n",
        "piid: \"  piid-70B0-1  \"\n",
        "---\n\nContract body.\n"
    );
    std::fs::write(root.join("c-open.md"), c1_md)?;
    std::fs::write(
        root.join("c-west.md"),
        concat!(
            "---\n",
            "id: c-west\n",
            "title: Cross-Dateline Site\n",
            "type: contract\n",
            "start_date: \"2024\"\n",
            "end_date: \"2024-06-30\"\n",
            "lat: 10.0\n",
            "lon: -179.95\n",
            "ein: \"12-3456789\"\n",
            "---\n\nWest body.\n"
        ),
    )?;
    std::fs::write(
        root.join("r-hub.md"),
        concat!(
            "---\n",
            "id: r-hub\n",
            "title: Regional Hub\n",
            "type: region_brief\n",
            "country: US\n",
            "fips: \"22\"\n",
            "allocation: 5000\n",
            "sources: [c-open, \"secret:s-1\"]\n",
            "---\n\nHub.\n"
        ),
    )?;
    let parsed_c1 = parse_entry(c1_md)?;
    let hash_entry = compute_target_hash(&parsed_c1, &MetaAnchorTarget::Entry, None)?;
    write_meta(
        root,
        "c-open",
        &MetaRecord {
            id: "v-1".into(),
            ts: Utc::now(),
            author: "verifier".into(),
            kind: MetaKind::Verification,
            target: "entry".into(),
            quote: None,
            value_hash: Some(hash_entry),
            anchored_excerpt: None,
            anchored_excerpt_truncated: false,
            source_ref: Some("usaspending".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([
                ("source_tier".into(), serde_json::json!("1B")),
                ("source_hash".into(), serde_json::json!("sha256:abc")),
                ("layer_hash".into(), serde_json::json!("sha256:ocr1")),
                ("as_of".into(), serde_json::json!("2025-03-01")),
            ]),
            note: "Checked".into(),
        },
    )
}

#[test]
fn projects_all_protocol_tables_rtree_antimeridian_and_rebuild_oracle() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path().join("pub-kb");
    let yaml = proto_kb_yaml("pub");
    seed_primary_kb(&root, &yaml)?;
    let schema = KbSchema::parse_yaml(&yaml)?;

    let mut idx = SqliteIndex::open_in_memory()?;
    assert!(
        idx.has_rtree_support(),
        "bundled rusqlite must enable RTree"
    );
    let src = KbDiskSource {
        kb_name: "pub",
        root_dir: &root,
        schema: &schema,
        schema_raw: &yaml,
    };
    idx.sync_kb(&src)?;

    let scope = ReadScope::from_kbs(["pub"]);

    // Temporal overlap includes open-ended c-open in 2027, excludes closed 2024 c-west
    let (q_start, q_end, _) = parse_temporal_bounds("2027").ok_or("parse year failed")?;
    let overlaps = idx.query_temporal_overlaps(&scope, q_start, q_end)?;
    assert_eq!(overlaps.len(), 1);
    assert_eq!(overlaps[0].id, "c-open");
    assert!(overlaps[0].end_open);
    assert_eq!(overlaps[0].end_excl_s, i64::MAX);

    // Antimeridian R*Tree query finds BOTH 179.95E and -179.95W within 25km
    let within = idx.query_locations_within(&scope, 10.0, 179.95, 25.0)?;
    let ids: Vec<&str> = within.iter().map(|(_, id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["c-open", "c-west"]);

    // Address normalization matches ignoring trailing punctuation/case
    let by_addr = idx.query_locations_by_address(&scope, "100 MAIN ST.")?;
    assert_eq!(by_addr.len(), 1);
    assert_eq!(normalize_address("  100 Main St., "), "100 main st");

    // Quantifiable integer micros & summable flag (ceiling vs per_diem rate)
    let qtys = idx.query_quantities(&scope, Some("USD"), None)?;
    assert_eq!(qtys.len(), 3);
    let ceiling = qtys
        .iter()
        .find(|q| q.slot == "ceiling")
        .ok_or("no ceiling")?;
    assert_eq!(ceiling.value_micros, 1_250_000_500_000);
    assert!(ceiling.summable);
    let rate = qtys.iter().find(|q| q.slot == "rate").ok_or("no rate")?;
    assert!(!rate.summable);

    // Identifiers, aliases, and verifications
    let idents = idx.query_by_identifier(&scope, Some("piid"), "PIID-70B0-1")?;
    assert_eq!(idents.len(), 1);
    assert_eq!(idents[0].id, "c-open");
    let aliases = idx.query_by_alias(&scope, "PAC-FAC")?;
    assert_eq!(aliases.len(), 1);
    let verifs = idx.query_verifications(&scope, Some("fresh"), Some("1B"))?;
    assert_eq!(verifs.len(), 1);
    assert_eq!(verifs[0].layer_hash.as_deref(), Some("sha256:ocr1"));

    // Hub spokes filter out unauthorized 'secret:s-1' under pub-only scope
    let spokes = idx.query_hub_spokes(&scope, "pub", "r-hub")?;
    assert_eq!(spokes.len(), 1);
    assert_eq!(spokes[0].spoke_id, "c-open");

    // Modify + Delete entry verifies paired RTree cleanup & incremental vs fresh rebuild equivalence
    std::fs::remove_file(root.join("c-west.md"))?;
    idx.sync_kb(&src)?;
    let within_after = idx.query_locations_within(&scope, 10.0, 179.95, 25.0)?;
    assert_eq!(within_after.len(), 1);
    assert_eq!(within_after[0].1, "c-open");

    let mut fresh = SqliteIndex::open_in_memory()?;
    fresh.sync_kb(&src)?;
    assert_eq!(canonical_index_dump(&idx)?, canonical_index_dump(&fresh)?);
    Ok(())
}

fn seed_secret_kb(sec_dir: &Path, sec_yaml: &str) -> TestResult {
    std::fs::create_dir_all(sec_dir)?;
    std::fs::write(sec_dir.join("kb.yaml"), sec_yaml)?;
    let sec_entry = concat!(
        "---\n",
        "id: s-1\n",
        "title: Secret Site\n",
        "type: contract\n",
        "aliases: [\"shadow-alias\"]\n",
        "start_date: \"2025-01-01\"\n",
        "lat: 38.8977\n",
        "lon: -77.0365\n",
        "address: \"1600 Penn Ave\"\n",
        "amount_usd: 999999\n",
        "piid: \"SEC-001\"\n",
        "---\n\nSecret.\n"
    );
    std::fs::write(sec_dir.join("s-1.md"), sec_entry)?;
    let parsed_sec = parse_entry(sec_entry)?;
    let h_sec = compute_target_hash(&parsed_sec, &MetaAnchorTarget::Entry, None)?;
    write_meta(
        sec_dir,
        "s-1",
        &MetaRecord {
            id: "vs-1".into(),
            ts: Utc::now(),
            author: "sec".into(),
            kind: MetaKind::Verification,
            target: "entry".into(),
            quote: None,
            value_hash: Some(h_sec),
            anchored_excerpt: None,
            anchored_excerpt_truncated: false,
            source_ref: Some("archive".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([("source_tier".into(), serde_json::json!("1A"))]),
            note: "Verified".into(),
        },
    )
}

#[test]
fn protocol_readers_enforce_read_scope_isolation_across_kbs() -> TestResult {
    let tmp = TempDir::new()?;
    let pub_dir = tmp.path().join("pub");
    let sec_dir = tmp.path().join("secret");
    std::fs::create_dir_all(&pub_dir)?;
    let pub_yaml = proto_kb_yaml("pub");
    let sec_yaml = proto_kb_yaml("secret");
    std::fs::write(pub_dir.join("kb.yaml"), &pub_yaml)?;
    seed_secret_kb(&sec_dir, &sec_yaml)?;

    let pub_hub = concat!(
        "---\n",
        "id: p-hub\n",
        "title: Public Hub\n",
        "type: region_brief\n",
        "sources: [\"secret:s-1\"]\n",
        "---\n\nPub hub.\n"
    );
    std::fs::write(pub_dir.join("p-hub.md"), pub_hub)?;

    let mut idx = SqliteIndex::open_in_memory()?;
    let p_schema = KbSchema::parse_yaml(&pub_yaml)?;
    let s_schema = KbSchema::parse_yaml(&sec_yaml)?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "pub",
        root_dir: &pub_dir,
        schema: &p_schema,
        schema_raw: &pub_yaml,
    })?;
    idx.sync_kb(&KbDiskSource {
        kb_name: "secret",
        root_dir: &sec_dir,
        schema: &s_schema,
        schema_raw: &sec_yaml,
    })?;

    let pub_only = ReadScope::from_kbs(["pub"]);
    assert!(idx
        .query_temporal_overlaps(&pub_only, 0, i64::MAX)?
        .is_empty());
    assert!(idx
        .query_locations_within(&pub_only, 38.8977, -77.0365, 50.0)?
        .is_empty());
    assert!(idx
        .query_locations_by_address(&pub_only, "1600 Penn Ave")?
        .is_empty());
    assert!(idx.query_quantities(&pub_only, None, None)?.is_empty());
    assert!(idx
        .query_by_identifier(&pub_only, None, "SEC-001")?
        .is_empty());
    assert!(idx.query_by_alias(&pub_only, "shadow-alias")?.is_empty());
    assert!(idx.query_hub_spokes(&pub_only, "pub", "p-hub")?.is_empty());
    assert!(idx.query_verifications(&pub_only, None, None)?.is_empty());

    let both = ReadScope::from_kbs(["pub", "secret"]);
    assert_eq!(
        idx.query_locations_within(&both, 38.8977, -77.0365, 50.0)?
            .len(),
        1
    );
    assert_eq!(idx.query_hub_spokes(&both, "pub", "p-hub")?.len(), 1);
    assert_eq!(
        idx.query_verifications(&both, Some("fresh"), None)?.len(),
        1
    );
    Ok(())
}
