#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::Utc;
use fes2_index::{compute_epistemic_summary, KbDiskSource, SqliteIndex};
use fes2_model::{
    parse_meta_jsonl_bytes_tolerant, EpistemicState, KbSchema, MetaAnchorTarget, MetaKind,
    MetaRecord, ReadScope,
};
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

fn make_verif(id: &str, value_hash: String) -> MetaRecord {
    MetaRecord {
        id: id.into(),
        ts: Utc::now(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: "block:^b1".into(),
        quote: None,
        value_hash: Some(value_hash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://sec.gov/Archives/edgar/data/10k.htm".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Confirmed against 10-K.".into(),
    }
}

fn seed_claims_with_corrupt_meta_variants(root: &Path) {
    let c1_md = "---\nid: c-1\ntitle: Contested Claim\ntype: claim\nstatus: draft\n---\n\nPrimary finding paragraph. ^b1\n";
    let c2_md = "---\nid: c-2\ntitle: Torn UTF8 Claim\ntype: claim\nstatus: draft\n---\n\nCorroborated statement. ^b1\n";
    std::fs::write(root.join("claims/c-1.md"), c1_md).unwrap();
    std::fs::write(root.join("claims/c-2.md"), c2_md).unwrap();

    let target = MetaAnchorTarget::parse("^b1").unwrap();
    let hash_c1 = compute_target_hash(&parse_entry(c1_md).unwrap(), &target, None).unwrap();
    let hash_c2 = compute_target_hash(&parse_entry(c2_md).unwrap(), &target, None).unwrap();

    // c-1: valid verification -> corrupt mid-file line -> valid open challenge -> truncated tail.
    let challenge_c1 = MetaRecord::simple(
        "m-ch1".into(),
        Utc::now(),
        "reviewer".into(),
        MetaKind::Challenge,
        "Disputed restatement footnote.".into(),
    );
    let mut raw_meta_c1 = encode_meta_jsonl_line(&make_verif("m-v1", hash_c1)).unwrap();
    raw_meta_c1.push_str("{corrupt-mid-file-line}\n");
    raw_meta_c1.push_str(&encode_meta_jsonl_line(&challenge_c1).unwrap());
    raw_meta_c1
        .push_str("{\"id\":\"m-truncated\",\"ts\":\"2026-12-18T00:00:00Z\",\"kind\":\"work_");
    std::fs::write(root.join(".kb/meta/c-1.jsonl"), raw_meta_c1).unwrap();

    // c-2: valid verification + open challenge followed by a torn multibyte UTF-8 sequence
    // (leading 0xC3 of 'é' and leading 0xF0 0x9F of an emoji without continuation bytes).
    let challenge_c2 = MetaRecord::simple(
        "m-ch2".into(),
        Utc::now(),
        "reviewer".into(),
        MetaKind::Challenge,
        "Pending currency check.".into(),
    );
    let mut raw_meta_c2 = encode_meta_jsonl_line(&make_verif("m-v2", hash_c2))
        .unwrap()
        .into_bytes();
    raw_meta_c2.extend_from_slice(encode_meta_jsonl_line(&challenge_c2).unwrap().as_bytes());
    raw_meta_c2.extend_from_slice(b"{\"id\":\"m-torn-utf8\",\"note\":\"caf\xc3");
    std::fs::write(root.join(".kb/meta/c-2.jsonl"), raw_meta_c2).unwrap();
}

#[test]
fn tolerant_sync_preserves_epistemics_across_midfile_corrupt_and_torn_multibyte_utf8() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    std::fs::create_dir_all(root.join("claims")).unwrap();
    std::fs::create_dir_all(root.join(".kb/meta")).unwrap();
    std::fs::write(root.join("kb.yaml"), SCHEMA_YAML).unwrap();
    seed_claims_with_corrupt_meta_variants(&root);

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
    assert!(stats.warnings.iter().any(|w| w.contains("c-2.jsonl")));
    assert_eq!(idx.list_corrupt_meta_files("testkb").unwrap().len(), 2);
    assert_eq!(
        idx.list_meta_records_for_entry("testkb", "c-1")
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        idx.list_meta_records_for_entry("testkb", "c-2")
            .unwrap()
            .len(),
        2
    );

    let scope = ReadScope::from_kbs(["testkb"]);
    for id in ["c-1", "c-2"] {
        let verif_rows: i64 = idx
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM idx_verification WHERE kb = 'testkb' AND id = ?1 AND state = 'fresh'",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(verif_rows, 1, "idx_verification wiped on {id}");

        let ep = compute_epistemic_summary(&idx, "testkb", id, &scope).unwrap();
        assert_eq!(ep.verified_anchors, 1, "verified_anchors wiped on {id}");
        assert_eq!(ep.open_challenges, 1, "open_challenges wiped on {id}");
        assert_eq!(ep.state, EpistemicState::Contested);
    }
}

#[test]
fn corrupt_delete_tombstone_line_still_enforces_delete_boundary() {
    let pre = MetaRecord::simple(
        "m-pre".into(),
        Utc::now(),
        "old-worker".into(),
        MetaKind::Challenge,
        "Pre-delete challenge.".into(),
    );
    let post = MetaRecord::simple(
        "m-post".into(),
        Utc::now(),
        "new-worker".into(),
        MetaKind::WorkLog,
        "Post-recreation note.".into(),
    );
    let mut raw = Vec::new();
    raw.extend_from_slice(encode_meta_jsonl_line(&pre).unwrap().as_bytes());
    // Corrupted tombstone line (torn mid-write after `"verdict":"deleted"`).
    raw.extend_from_slice(
        b"{\"id\":\"m-del\",\"kind\":\"work_log\",\"verdict\":\"deleted\",\"data\":{\"tomb\xf0\x9f\n",
    );
    raw.extend_from_slice(encode_meta_jsonl_line(&post).unwrap().as_bytes());

    let ledger = parse_meta_jsonl_bytes_tolerant(&raw);
    assert_eq!(ledger.all_records.len(), 2);
    assert_eq!(ledger.skipped_lines.len(), 1);
    assert_eq!(ledger.skipped_lines[0].line_number, 2);
    assert_eq!(
        ledger.active_records.len(),
        1,
        "pre-delete record before corrupt tombstone must not resurrect: {:?}",
        ledger.active_records
    );
    assert_eq!(ledger.active_records[0].id, "m-post");
}
