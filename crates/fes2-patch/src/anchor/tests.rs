//! Unit tests for anchor hashing, stale-anchor diffs and reading `.kb/meta/` JSONL lines.

use super::{
    collapse_ascii_whitespace, compute_blake3_hex, compute_sha256_hex, compute_stale_anchor_diff,
    compute_target_hash, evaluate_verification, legacy_blake3_canonical_json, parse_meta_jsonl,
    truncate_anchored_excerpt,
};
use fes2_model::{MetaAnchorTarget, MetaKind, MetaRecord, VerificationStatus};
use serde_json::json;

#[test]
fn field_hash_uses_jcs_sha256_and_verifies_legacy_blake3_readonly() {
    assert_eq!(collapse_ascii_whitespace("  a \n\t b\r\n c  "), "a b c");
    let md = "---\nid: e1\ntitle: Test\ntype: note\nmeta:\n  b: 1.0\n  a: { y: true, x: hi }\n---\nBody.\n";
    let doc = crate::parse_entry(md).unwrap();
    let target = MetaAnchorTarget::Field("meta".into());
    let h = compute_target_hash(&doc, &target, None).unwrap();
    assert!(h.starts_with("sha256:"), "got {h}");
    assert_eq!(
        h,
        fes2_model::jcs::canonical_json_sha256(&doc.fields["meta"]).unwrap()
    );
    let mut rec = MetaRecord::simple(
        "m1".into(),
        chrono::Utc::now(),
        "auditor".into(),
        MetaKind::Verification,
        "ok".into(),
    );
    rec.target = "field:meta".into();
    rec.value_hash = Some(h);
    assert_eq!(
        evaluate_verification(&doc, &rec),
        Some(VerificationStatus::Fresh)
    );

    // Historical blake3: record remains Fresh on unchanged field and Stale on mutation.
    let leg = compute_blake3_hex(legacy_blake3_canonical_json(&doc.fields["meta"]).as_bytes());
    rec.value_hash = Some(leg);
    assert_eq!(
        evaluate_verification(&doc, &rec),
        Some(VerificationStatus::Fresh)
    );
    let edited = crate::parse_entry(&md.replace("x: hi", "x: bye")).unwrap();
    assert!(matches!(
        evaluate_verification(&edited, &rec),
        Some(VerificationStatus::Stale { .. })
    ));

    // UTF-16 vs UTF-8 key sorting: new sha256: uses RFC 8785 JCS UTF-16 order.
    let a = json!({"b": 1, "a": {"y": true, "x": "hi"}});
    let b = json!({"a": {"x": "hi", "y": true}, "b": 1});
    assert_eq!(
        legacy_blake3_canonical_json(&a),
        legacy_blake3_canonical_json(&b)
    );
}

#[test]
fn rejects_corrupt_meta_jsonl_with_line_number() {
    let err = parse_meta_jsonl("{\"not\": \"a meta record\"}\n").unwrap_err();
    assert!(err.message.contains("line 1"));
}

#[test]
fn truncate_anchored_excerpt_respects_utf8_char_boundaries() {
    let s = "abc🦀def";
    let (cut, truncated) = truncate_anchored_excerpt(s, 5);
    assert!(truncated);
    assert_eq!(cut, "abc");
    let (full, not_trunc) = truncate_anchored_excerpt(s, 32);
    assert!(!not_trunc);
    assert_eq!(full, s);
}

#[test]
fn stale_diff_handles_legacy_record_without_prior_excerpt_and_superseded_layer() {
    let doc =
        crate::parse_entry("---\nid: e1\ntitle: Test\ntype: claim\n---\nNew body.\n").unwrap();
    let mut legacy = MetaRecord::simple(
        "m-old".into(),
        chrono::Utc::now(),
        "auditor".into(),
        MetaKind::Verification,
        "verified".into(),
    );
    legacy.value_hash = Some("blake3:old".into());
    let st = VerificationStatus::Stale {
        recorded_hash: "blake3:old".into(),
        current_hash: Some("blake3:new".into()),
        reason: "content at 'entry' changed since verification".into(),
    };
    let diff = compute_stale_anchor_diff(&doc, &legacy, &st).unwrap();
    assert_eq!(diff.reason, "prior_excerpt_unavailable");
    assert_eq!(diff.prior_excerpt, None);
    assert!(diff.current_excerpt.is_some());
    assert_eq!(diff.unified_diff, None);

    let mut layer_rec = MetaRecord::simple(
        "m-layer".into(),
        chrono::Utc::now(),
        "auditor".into(),
        MetaKind::Verification,
        "verified".into(),
    );
    layer_rec.value_hash = Some(compute_blake3_hex(doc.raw.as_bytes()));
    let layer_st = VerificationStatus::Stale {
        recorded_hash: "sha256:oldlayer".into(),
        current_hash: Some("sha256:newlayer".into()),
        reason:
            "anchored artifact layer_hash 'sha256:oldlayer' was superseded by 'sha256:newlayer'"
                .into(),
    };
    let ldiff = compute_stale_anchor_diff(&doc, &layer_rec, &layer_st).unwrap();
    assert_eq!(ldiff.reason, "layer_superseded");
    assert_eq!(ldiff.prior_hash, "sha256:oldlayer");
    assert_eq!(ldiff.current_hash.as_deref(), Some("sha256:newlayer"));
    assert_eq!(ldiff.unified_diff, None);
}

#[test]
fn evaluates_object_split_dotted_field_and_rejects_unknown_hash_prefix() {
    let md = "---\nid: e1\ntitle: Test\ntype: claim\nprovenance:\n  model: editor-v1\n---\nBody.\n";
    let doc = crate::parse_entry(md).unwrap();
    let expected =
        fes2_model::compute_field_value_hash("provenance", &doc.fields["provenance"]).unwrap();
    let mut rec = MetaRecord::simple(
        "m-prov-1".into(),
        chrono::Utc::now(),
        "agent:checker".into(),
        MetaKind::Verification,
        "confidence score".into(),
    );
    rec.target = "field:provenance.agent_confidence".into();
    rec.value_hash = Some(expected);
    rec.data
        .insert("source_key".into(), json!("provenance.agent_confidence"));
    rec.data.insert("value".into(), json!(0.92));
    assert_eq!(
        evaluate_verification(&doc, &rec),
        Some(VerificationStatus::Fresh)
    );
    let edited = crate::parse_entry(&md.replace("editor-v1", "editor-v2")).unwrap();
    assert!(matches!(
        evaluate_verification(&edited, &rec),
        Some(VerificationStatus::Stale { .. })
    ));

    // The hash covers the sub-key itself once the file holds it, and an absent mapping is stale.
    let with_sub = crate::parse_entry(&md.replace(
        "  model: editor-v1\n",
        "  model: editor-v1\n  agent_confidence: 0.5\n",
    ))
    .unwrap();
    let absent = crate::parse_entry(&md.replace("provenance:\n  model: editor-v1\n", "")).unwrap();
    let mut empty_hash = rec.clone();
    empty_hash.value_hash =
        Some(fes2_model::compute_field_value_hash("provenance", &json!({})).unwrap());
    for (doc, rec) in [(&with_sub, &rec), (&absent, &empty_hash)] {
        assert!(matches!(
            evaluate_verification(doc, rec),
            Some(VerificationStatus::Stale { .. })
        ));
    }

    let mut bad_prefix = rec.clone();
    bad_prefix.target = "field:provenance.model".into();
    bad_prefix.data.clear();
    bad_prefix.value_hash = Some("md5:deadbeef".into());
    assert!(matches!(
        evaluate_verification(&doc, &bad_prefix),
        Some(VerificationStatus::Stale { .. })
    ));
}

#[test]
fn all_meta_anchor_targets_write_sha256_and_verify_legacy_blake3_readonly() {
    let md = "---\nid: e1\ntitle: River Survey\ntype: note\nstatus: open\n---\n# Findings\n\nThe river rose 7 feet yesterday. ^para-1\n\nStill rising.\n";
    let doc = crate::parse_entry(md).unwrap();

    let cases: Vec<(MetaAnchorTarget, Option<&str>, String, String)> = vec![
        (
            MetaAnchorTarget::Entry,
            None,
            compute_blake3_hex(doc.raw.as_bytes()),
            md.replace("Still rising.", "Receding now."),
        ),
        (
            MetaAnchorTarget::Field("status".into()),
            None,
            compute_blake3_hex(legacy_blake3_canonical_json(&doc.fields["status"]).as_bytes()),
            md.replace("status: open", "status: closed"),
        ),
        (
            MetaAnchorTarget::Block("para-1".into()),
            None,
            compute_blake3_hex(b"The river rose 7 feet yesterday."),
            md.replace("7 feet", "8 feet"),
        ),
        (
            MetaAnchorTarget::Heading("findings".into()),
            None,
            compute_blake3_hex(
                b"# Findings The river rose 7 feet yesterday. ^para-1 Still rising.",
            ),
            md.replace("Still rising.", "Dropped."),
        ),
        (
            MetaAnchorTarget::Quote,
            Some("river rose\n  7 feet"),
            compute_blake3_hex(b"river rose 7 feet"),
            md.replace("7 feet", "9 feet"),
        ),
    ];

    for (target, quote, legacy_b3, edited_md) in cases {
        let h = compute_target_hash(&doc, &target, quote).unwrap();
        assert!(
            h.starts_with("sha256:") && h.len() == "sha256:".len() + 64,
            "target {:?} must write sha256:, got {h}",
            target
        );

        let mut rec = MetaRecord::simple(
            "m-new".into(),
            chrono::Utc::now(),
            "auditor".into(),
            MetaKind::Verification,
            "verified".into(),
        );
        rec.target = target.to_compact_string();
        rec.quote = quote.map(str::to_owned);
        rec.value_hash = Some(h);
        assert_eq!(
            evaluate_verification(&doc, &rec),
            Some(VerificationStatus::Fresh),
            "new sha256 record should be Fresh for {:?}",
            target
        );

        let edited = crate::parse_entry(&edited_md).unwrap();
        assert!(
            matches!(
                evaluate_verification(&edited, &rec),
                Some(VerificationStatus::Stale { .. })
            ),
            "new sha256 record should be Stale after edit for {:?}",
            target
        );

        // Legacy blake3 record stays Fresh on unchanged entry and turns Stale on edit.
        rec.value_hash = Some(legacy_b3);
        assert_eq!(
            evaluate_verification(&doc, &rec),
            Some(VerificationStatus::Fresh),
            "legacy blake3 record must remain Fresh for {:?}",
            target
        );
        assert!(
            matches!(
                evaluate_verification(&edited, &rec),
                Some(VerificationStatus::Stale { .. })
            ),
            "legacy blake3 record must turn Stale after edit for {:?}",
            target
        );
    }

    // Optimistic concurrency hashes (`content_hash`, `frontmatter_hash`, `body_hash`) stay blake3:.
    assert!(compute_blake3_hex(doc.raw.as_bytes()).starts_with("blake3:"));
    let (fm_h, body_h) = crate::compute_layer_hashes(&doc.raw);
    assert!(fm_h.starts_with("blake3:"));
    assert!(body_h.starts_with("blake3:"));
}

#[test]
fn exact_passage_sha256_digests_and_legacy_blake3_missing_targets() {
    let md = "---\nid: e1\ntitle: River Survey\ntype: note\nstatus: open\n---\n# Findings\n\nThe river rose 7 feet yesterday. ^para-1\n\nStill rising.\n";
    let doc = crate::parse_entry(md).unwrap();
    assert_eq!(
        compute_target_hash(&doc, &MetaAnchorTarget::Block("para-1".into()), None).unwrap(),
        compute_sha256_hex(b"The river rose 7 feet yesterday.")
    );
    assert_eq!(
        compute_target_hash(&doc, &MetaAnchorTarget::Heading("findings".into()), None).unwrap(),
        compute_sha256_hex(b"# Findings The river rose 7 feet yesterday. ^para-1 Still rising.")
    );
    assert_eq!(
        compute_target_hash(&doc, &MetaAnchorTarget::Quote, Some("river rose\n  7 feet")).unwrap(),
        compute_sha256_hex(b"river rose 7 feet")
    );

    let stripped = crate::parse_entry(
        "---\nid: e1\ntitle: River Survey\ntype: note\nstatus: open\n---\nUnrelated.\n",
    )
    .unwrap();
    for (target, quote, legacy_b3) in [
        (
            "block:^para-1",
            None,
            compute_blake3_hex(b"The river rose 7 feet yesterday."),
        ),
        ("heading:findings", None, compute_blake3_hex(b"# Findings")),
        (
            "quote",
            Some("river rose 7 feet"),
            compute_blake3_hex(b"river rose 7 feet"),
        ),
    ] {
        let mut missing_rec = MetaRecord::simple(
            "m-miss".into(),
            chrono::Utc::now(),
            "auditor".into(),
            MetaKind::Verification,
            "verified".into(),
        );
        missing_rec.target = target.into();
        missing_rec.quote = quote.map(str::to_owned);
        missing_rec.value_hash = Some(legacy_b3);
        let status = evaluate_verification(&stripped, &missing_rec).unwrap();
        assert!(
            matches!(
                status,
                VerificationStatus::Stale {
                    current_hash: None,
                    ..
                }
            ),
            "removed {target} must report Stale with current_hash=None: {status:?}"
        );
        let diff = compute_stale_anchor_diff(&stripped, &missing_rec, &status).unwrap();
        assert_eq!(diff.reason, "anchor_removed", "target={target}");
    }
}
