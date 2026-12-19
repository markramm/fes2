//! Write-side and verification-side `value_hash` parity against Pyrite's ADR-0055 §3.2
//! `meta/hash/` vectors and `fixtures/typed/.kb/meta/river-survey.jsonl`.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use chrono::Utc;
use fes2_model::{ErrorCode, MetaAnchorTarget, MetaKind, MetaRecord, VerificationStatus};
use fes2_patch::{
    anchor::compute_target_hash_with_data, compute_blake3_hex, compute_target_hash,
    evaluate_verification, parse_entry,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

fn load_pyrite_hash_vector(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("tests/conformance/pyrite/meta/hash")
        .join(format!("{name}.json"));
    let raw = fs::read_to_string(&path).expect("read pyrite hash vector");
    serde_json::from_str(&raw).expect("parse pyrite hash vector")
}

fn make_verif(target: &str, value_hash: String) -> MetaRecord {
    let mut rec = MetaRecord::simple(
        "v-1".into(),
        Utc::now(),
        "checker".into(),
        MetaKind::Verification,
        "verified".into(),
    );
    rec.target = target.to_owned();
    rec.value_hash = Some(value_hash);
    rec
}

#[test]
fn entry_target_hash_matches_pyrite_entry_content_vectors_and_keeps_legacy_blake3_readonly() {
    let base = load_pyrite_hash_vector("entry-content");
    let status_changed = load_pyrite_hash_vector("entry-content-status-changed");
    let check_recorded = load_pyrite_hash_vector("entry-content-check-recorded");
    let body_changed = load_pyrite_hash_vector("entry-content-body-changed");

    let doc_base = parse_entry(base["input"]["entry"].as_str().unwrap()).unwrap();
    let doc_status = parse_entry(status_changed["input"]["entry"].as_str().unwrap()).unwrap();
    let doc_check = parse_entry(check_recorded["input"]["entry"].as_str().unwrap()).unwrap();
    let doc_body = parse_entry(body_changed["input"]["entry"].as_str().unwrap()).unwrap();

    let h_base = compute_target_hash(&doc_base, &MetaAnchorTarget::Entry, None).unwrap();
    let h_status = compute_target_hash(&doc_status, &MetaAnchorTarget::Entry, None).unwrap();
    let h_check = compute_target_hash(&doc_check, &MetaAnchorTarget::Entry, None).unwrap();
    let h_body = compute_target_hash(&doc_body, &MetaAnchorTarget::Entry, None).unwrap();

    assert_eq!(h_base, base["expected"]["value_hash"].as_str().unwrap());
    assert_eq!(h_status, h_base);
    assert_eq!(h_check, h_base);
    assert_eq!(
        h_body,
        body_changed["expected"]["value_hash"].as_str().unwrap()
    );
    assert_ne!(h_body, h_base);

    // ADR-0055 §3.2: status change & check recording stay Fresh; body change turns Stale.
    let rec = make_verif("entry", h_base);
    assert_eq!(
        evaluate_verification(&doc_base, &rec),
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(
        evaluate_verification(&doc_status, &rec),
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(
        evaluate_verification(&doc_check, &rec),
        Some(VerificationStatus::Fresh)
    );
    assert!(matches!(
        evaluate_verification(&doc_body, &rec),
        Some(VerificationStatus::Stale { .. })
    ));

    // Legacy blake3: entry record remains readable (Fresh on identical bytes, Stale on edit).
    let legacy_rec = make_verif("entry", compute_blake3_hex(doc_base.raw.as_bytes()));
    assert_eq!(
        evaluate_verification(&doc_base, &legacy_rec),
        Some(VerificationStatus::Fresh)
    );
    assert!(matches!(
        evaluate_verification(&doc_status, &legacy_rec),
        Some(VerificationStatus::Stale { .. })
    ));
}

#[test]
fn whole_list_sources_and_item_hashes_match_pyrite_fixtures_and_vectors() {
    // Exact Pyrite conformance fixture `fixtures/typed/notes/river-survey.md`.
    let river_survey = "\
---
id: river-survey
type: source_note
title: River survey
status: draft
tags: [river, survey]
rating: 3
links:
  - target: ada-example
    relation: authored_by
sources:
  - url: https://example.org/report
    title: Field report
    quote: The river rose.
    verified: true
    verified_date: 2026-02-01
claims:
  - id: c1
    assertion: The gauge read 7.
    value: 7
    outcome: supported
---
The river rose in March, as [[ada-example]] recorded.
";
    let doc = parse_entry(river_survey).unwrap();

    // Whole-list `field:sources` hash must match Pyrite's `fixtures/typed/.kb/meta/river-survey.jsonl` r-0002.
    let expected_river_sources_hash =
        "sha256:9d0a1d1546befeae17d02e3cadfaafb1767ecb97f9e28b9310b9b5011d95a908";
    let actual_sources_hash =
        compute_target_hash(&doc, &MetaAnchorTarget::Field("sources".into()), None).unwrap();
    assert_eq!(actual_sources_hash, expected_river_sources_hash);

    // Editing a closed split-list key (`verified_date`) must NOT stale `field:sources`.
    let edited_split =
        river_survey.replace("verified_date: 2026-02-01", "verified_date: 2026-03-01");
    let doc_edited_split = parse_entry(&edited_split).unwrap();
    let rec_sources = make_verif("field:sources", expected_river_sources_hash.to_owned());
    assert_eq!(
        evaluate_verification(&doc_edited_split, &rec_sources),
        Some(VerificationStatus::Fresh)
    );

    // Item-scoped `field:sources` and `field:claims` must match Pyrite's `source-item-bare` / `claim-item-bare`.
    let src_vec = load_pyrite_hash_vector("source-item-bare");
    let mut src_data = BTreeMap::new();
    src_data.insert("item_id".to_owned(), json!("https://example.org/report"));
    let actual_src_item = compute_target_hash_with_data(
        &doc,
        &MetaAnchorTarget::Field("sources".into()),
        None,
        &src_data,
    )
    .unwrap();
    assert_eq!(
        actual_src_item,
        src_vec["expected"]["value_hash"].as_str().unwrap()
    );

    let claim_vec = load_pyrite_hash_vector("claim-item-bare");
    let mut claim_data = BTreeMap::new();
    claim_data.insert("item_id".to_owned(), json!("c1"));
    let actual_claim_item = compute_target_hash_with_data(
        &doc,
        &MetaAnchorTarget::Field("claims".into()),
        None,
        &claim_data,
    )
    .unwrap();
    assert_eq!(
        actual_claim_item,
        claim_vec["expected"]["value_hash"].as_str().unwrap()
    );
}

#[test]
fn field_hash_normalizes_offset_datetimes_refuses_unhashable_and_isolates_unrelated_fields() {
    let dt_vec = load_pyrite_hash_vector("datetime-offset");
    let md = "\
---
id: dt-note
type: note
title: Offset timestamp note
observed_at: 2026-03-04T10:20:30.500+02:00
naive_unrelated: 2026-03-04T10:20:30
big_int: 9007199254740992
---
Body text.
";
    let doc = parse_entry(md).unwrap();

    // Anchoring `field:observed_at` succeeds despite unrelated `naive_unrelated` / `big_int`,
    // and normalizes the offset timestamp to UTC RFC 3339 matching Pyrite's `datetime-offset`.
    let h_obs =
        compute_target_hash(&doc, &MetaAnchorTarget::Field("observed_at".into()), None).unwrap();
    assert_eq!(h_obs, dt_vec["expected"]["value_hash"].as_str().unwrap());

    let rec_obs = make_verif("field:observed_at", h_obs);
    assert_eq!(
        evaluate_verification(&doc, &rec_obs),
        Some(VerificationStatus::Fresh)
    );

    // Anchoring `field:title` also succeeds cleanly (unrelated fields don't poison it).
    let h_title =
        compute_target_hash(&doc, &MetaAnchorTarget::Field("title".into()), None).unwrap();
    assert!(h_title.starts_with("sha256:"));

    // Anchoring `field:naive_unrelated` or `field:big_int` directly MUST refuse per ADR-0055 §3.2.
    let err_naive = compute_target_hash(
        &doc,
        &MetaAnchorTarget::Field("naive_unrelated".into()),
        None,
    )
    .unwrap_err();
    assert_eq!(err_naive.code, ErrorCode::ValidationFailed);
    assert!(
        err_naive.message.contains("datetime_without_offset"),
        "{}",
        err_naive.message
    );

    let err_big =
        compute_target_hash(&doc, &MetaAnchorTarget::Field("big_int".into()), None).unwrap_err();
    assert_eq!(err_big.code, ErrorCode::ValidationFailed);
    assert!(
        err_big.message.contains("integer_out_of_range"),
        "{}",
        err_big.message
    );
}
