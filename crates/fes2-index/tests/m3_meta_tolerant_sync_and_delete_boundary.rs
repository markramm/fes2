#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::Utc;
use fes2_index::{compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{EpistemicState, KbSchema, MetaAnchorTarget, MetaKind, MetaRecord, ReadScope};
use fes2_patch::{compute_target_hash, encode_meta_jsonl_line, parse_entry};
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const SCHEMA_YAML: &str = r#"version: 1
name: testkb
types:
  claim:
    fields:
      status:
        type: select
        options: [draft, verified]
"#;

fn seed_claims_with_truncated_meta_tails(root: &Path) {
    let c1_md = "---\nid: c-1\ntitle: Contested Claim\ntype: claim\nstatus: draft\n---\n\nPrimary finding paragraph. ^b1\n";
    let c2_md = "---\nid: c-2\ntitle: Verified Claim\ntype: claim\nstatus: draft\n---\n\nCorroborated statement. ^b1\n";
    std::fs::write(root.join("claims/c-1.md"), c1_md).unwrap();
    std::fs::write(root.join("claims/c-2.md"), c2_md).unwrap();

    let target = MetaAnchorTarget::parse("^b1").unwrap();
    let hash_c1 = compute_target_hash(&parse_entry(c1_md).unwrap(), &target, None).unwrap();
    let hash_c2 = compute_target_hash(&parse_entry(c2_md).unwrap(), &target, None).unwrap();

    let verif_c1 = MetaRecord {
        id: "m-v1".into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: target.to_compact_string(),
        quote: None,
        value_hash: Some(hash_c1),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://sec.gov/Archives/edgar/data/10k.htm".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Confirmed against 10-K.".into(),
    };
    let challenge_c1 = MetaRecord::simple(
        "m-ch1".into(),
        Utc::now(),
        "reviewer".into(),
        MetaKind::Challenge,
        "Disputed restatement footnote.".into(),
    );
    let mut raw_meta_c1 = encode_meta_jsonl_line(&verif_c1).unwrap();
    raw_meta_c1.push_str(&encode_meta_jsonl_line(&challenge_c1).unwrap());
    raw_meta_c1
        .push_str("{\"id\":\"m-truncated\",\"ts\":\"2026-12-18T00:00:00Z\",\"kind\":\"work_");
    std::fs::write(root.join(".kb/meta/c-1.jsonl"), raw_meta_c1).unwrap();

    let verif_c2 = MetaRecord {
        id: "m-v2".into(),
        value_hash: Some(hash_c2),
        ..verif_c1
    };
    let mut raw_meta_c2 = encode_meta_jsonl_line(&verif_c2).unwrap();
    raw_meta_c2.push_str("{truncated-trailing-line");
    std::fs::write(root.join(".kb/meta/c-2.jsonl"), raw_meta_c2).unwrap();
}

#[test]
fn tolerant_sync_preserves_verifications_and_open_challenges_before_truncated_line() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    std::fs::create_dir_all(root.join("claims")).unwrap();
    std::fs::create_dir_all(root.join(".kb/meta")).unwrap();
    std::fs::write(root.join("kb.yaml"), SCHEMA_YAML).unwrap();
    seed_claims_with_truncated_meta_tails(&root);

    let schema = KbSchema::parse_yaml(SCHEMA_YAML).unwrap();
    let mut idx = SqliteIndex::open_in_memory().unwrap();
    let stats = idx
        .sync_kb(&KbDiskSource {
            kb_name: "testkb",
            root_dir: &root,
            schema: &schema,
            schema_raw: SCHEMA_YAML,
        })
        .unwrap();

    assert!(stats.warnings.iter().any(|w| w.contains("c-1.jsonl")));
    assert_eq!(idx.list_corrupt_meta_files("testkb").unwrap().len(), 2);
    assert_eq!(
        idx.list_meta_records_for_entry("testkb", "c-1")
            .unwrap()
            .len(),
        2
    );

    let verif_rows: i64 = idx
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM idx_verification WHERE kb = 'testkb' AND id = 'c-1' AND state = 'fresh'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(verif_rows, 1);

    let scope = ReadScope::from_kbs(["testkb"]);
    let ep_c1 = compute_epistemic_summary(&idx, "testkb", "c-1", &scope).unwrap();
    assert_eq!(ep_c1.verified_anchors, 1);
    assert_eq!(ep_c1.open_challenges, 1);
    assert_eq!(ep_c1.state, EpistemicState::Contested);

    let ep_c2 = compute_epistemic_summary(&idx, "testkb", "c-2", &scope).unwrap();
    assert_eq!(ep_c2.verified_anchors, 1);
    assert_eq!(ep_c2.open_challenges, 0);
    assert_eq!(ep_c2.state, EpistemicState::Verified);
}
