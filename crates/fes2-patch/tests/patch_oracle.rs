use chrono::Utc;
use fes2_model::{ErrorCode, MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, VerificationStatus};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, evaluate_verification, format_yaml_scalar, parse_entry,
    parse_entry_lenient,
};
use proptest::prelude::*;
use serde_json::json;

#[test]
fn parses_and_patches_zero_indented_yaml_lists_and_stage0_plain_markdown() {
    let pyrite_v1_style = concat!(
        "---\n",
        "id: note-v1\n",
        "title: AT&T *Special* Analysis\n",
        "type: note\n",
        "summary: >\n",
        "  Folded block with *markdown italics* & [brackets] on continuation lines.\n",
        "tags:\n",
        "- alpha\n",
        "- beta\n",
        "status: draft\n",
        "---\n\n",
        "# Heading\n",
    );
    let patched = apply_patch_ops(
        pyrite_v1_style,
        &[PatchOp::Set {
            field: "status".into(),
            value: json!("complete"),
        }],
    )
    .unwrap();
    assert!(patched.content.contains("tags:\n- alpha\n- beta\n"));
    assert!(patched.content.contains("status: complete\n"));

    let stage0 = "# Fleeting Lab Observation\n\nSaw 18% packet loss near [[claim-dns]]. ^obs-1\n";
    let parsed0 = parse_entry_lenient(stage0, "fleeting-obs").unwrap();
    assert_eq!(parsed0.fields.get("id"), Some(&json!("fleeting-obs")));
    assert_eq!(
        parsed0.fields.get("title"),
        Some(&json!("Fleeting Lab Observation"))
    );
    assert_eq!(parsed0.blocks[0].id, "obs-1");
    assert_eq!(parsed0.wikilinks[0].target_id, "claim-dns");
}

#[test]
fn refuses_unsafe_yaml_anchors_and_duplicate_keys() {
    let with_anchor = "---\nid: note-1\ntitle: &t Hello\nsummary: *t\ntype: note\n---\n# Body\n";
    let err = parse_entry(with_anchor).unwrap_err();
    assert_eq!(err.code, ErrorCode::UnsafeYamlConstruct);

    let with_dup = "---\nid: note-1\ntitle: One\ntitle: Two\ntype: note\n---\n# Body\n";
    let err_dup = parse_entry(with_dup).unwrap_err();
    assert_eq!(err_dup.code, ErrorCode::UnsafeYamlConstruct);
}

#[test]
fn preserves_comments_crlf_and_untouched_bytes() {
    let original = concat!(
        "---\r\n",
        "# Header comment that must survive\r\n",
        "id: adr-0005\r\n",
        "adr_number: \"0005\"\r\n",
        "status: proposed # inline status note\r\n",
        "\r\n",
        "# Reviewer reminder comment\r\n",
        "title: Agents as Users\r\n",
        "type: adr\r\n",
        "tags:\r\n",
        "  - ux\r\n",
        "---\r\n",
        "\r\n",
        "# Agents as Users\r\n",
        "\r\n",
        "```yaml\r\n",
        "# Not a heading inside code fence\r\n",
        "link: [[not-a-wikilink]]\r\n",
        "```\r\n",
        "\r\n",
        "Key figure is $42M across 14 sites. ^fig-1\r\n",
        "\r\n",
        "## Decision\r\n",
        "\r\n",
        "See [[adr-0003#surfaces|ADR 3]] and `[[ignored-inline-code]]`.\r\n",
    );

    // No-op patch writes zero byte changes
    let noop = apply_patch_ops(
        original,
        &[PatchOp::Set {
            field: "status".into(),
            value: json!("proposed"),
        }],
    )
    .unwrap();
    assert!(!noop.changed);
    assert_eq!(noop.content, original);

    // Real patch updates status (keeping inline comment!) and appends tag, leaving comments & CRLF intact
    let patched = apply_patch_ops(
        original,
        &[
            PatchOp::Set {
                field: "status".into(),
                value: json!("accepted"),
            },
            PatchOp::Append {
                field: "tags".into(),
                value: json!("agents"),
            },
        ],
    )
    .unwrap();
    assert!(patched.changed);
    assert!(patched
        .content
        .contains("# Header comment that must survive\r\n"));
    assert!(patched.content.contains("adr_number: \"0005\"\r\n"));
    assert!(patched
        .content
        .contains("status: accepted # inline status note\r\n"));
    assert!(patched
        .content
        .contains("\r\n# Reviewer reminder comment\r\n"));
    assert_eq!(patched.parsed.wikilinks.len(), 1);
    assert_eq!(patched.parsed.wikilinks[0].target_id, "adr-0003");
    assert_eq!(patched.parsed.headings.len(), 2);
}

#[test]
fn detects_verification_freshness_and_staleness_across_all_anchor_kinds() {
    let raw = concat!(
        "---\n",
        "id: claim-facility-budget\n",
        "title: FY26 Contract Ceiling\n",
        "type: claim\n",
        "amount: 42000000\n",
        "---\n\n",
        "# FY26 Contract Ceiling\n\n",
        "## Evidence\n\n",
        "The signed modification raised the ceiling to $42,000,000 across fourteen facilities. ^ceiling-fact\n\n",
        "## Caveats\n\n",
        "Option years remain unfunded.\n",
    );
    let doc = parse_entry(raw).unwrap();

    let field_target = MetaAnchorTarget::parse("field:amount").unwrap();
    let block_target = MetaAnchorTarget::parse("block:^ceiling-fact").unwrap();
    let heading_target = MetaAnchorTarget::parse("heading:evidence").unwrap();
    let quote_target = MetaAnchorTarget::parse("quote").unwrap();
    let quote_str = "raised the ceiling to $42,000,000 across   fourteen facilities.";

    let make_rec = |target: &str, hash: String, q: Option<&str>| MetaRecord {
        id: "m1".into(),
        ts: Utc::now(),
        author: "verifier-agent".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: q.map(str::to_owned),
        value_hash: Some(hash),
        source_ref: Some("mod-p0004.pdf#p2".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: std::collections::BTreeMap::new(),
        note: "Checked against signed PDF.".into(),
    };

    let rec_field = make_rec(
        "field:amount",
        compute_target_hash(&doc, &field_target, None).unwrap(),
        None,
    );
    let rec_block = make_rec(
        "block:^ceiling-fact",
        compute_target_hash(&doc, &block_target, None).unwrap(),
        None,
    );
    let rec_heading = make_rec(
        "heading:evidence",
        compute_target_hash(&doc, &heading_target, None).unwrap(),
        None,
    );
    let rec_quote = make_rec(
        "quote",
        compute_target_hash(&doc, &quote_target, Some(quote_str)).unwrap(),
        Some(quote_str),
    );

    // Editing unrelated section ("Caveats") keeps ALL four verifications Fresh!
    let unrelated = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceSection {
            heading: "Caveats".into(),
            content: "Option years 2 and 3 remain subject to appropriations.".into(),
        }],
    )
    .unwrap();
    for rec in [&rec_field, &rec_block, &rec_heading, &rec_quote] {
        assert_eq!(
            evaluate_verification(&unrelated.parsed, rec),
            Some(VerificationStatus::Fresh)
        );
    }

    // Editing `amount` marks ONLY `field:amount` Stale while body anchors stay Fresh!
    let edited_amount = apply_patch_ops(
        &unrelated.content,
        &[PatchOp::Set {
            field: "amount".into(),
            value: json!(45000000),
        }],
    )
    .unwrap();
    assert!(matches!(
        evaluate_verification(&edited_amount.parsed, &rec_field),
        Some(VerificationStatus::Stale { .. })
    ));
    assert_eq!(
        evaluate_verification(&edited_amount.parsed, &rec_quote),
        Some(VerificationStatus::Fresh)
    );

    // Editing the quoted block marks block, heading, and quote Stale!
    let edited_block = apply_patch_ops(
        &edited_amount.content,
        &[PatchOp::ReplaceBlock {
            block_id: "ceiling-fact".into(),
            content: "The signed modification raised the ceiling to $45,000,000 across fifteen facilities.".into(),
        }],
    )
    .unwrap();
    for rec in [&rec_block, &rec_heading, &rec_quote] {
        assert!(matches!(
            evaluate_verification(&edited_block.parsed, rec),
            Some(VerificationStatus::Stale { .. })
        ));
    }
}

proptest! {
    #[test]
    fn proptest_yaml_11_12_scalar_roundtrip_and_untouched_byte_survival(
        tricky_val in prop_oneof![
            Just("yes".to_owned()),
            Just("no".to_owned()),
            Just("on".to_owned()),
            Just("off".to_owned()),
            Just("0005".to_owned()),
            Just("2026-12-16".to_owned()),
            Just("42".to_owned()),
            Just("value: with # special [chars]".to_owned()),
            "[a-zA-Z0-9 _.:/#-]{0,48}",
        ],
        comment_txt in "[a-zA-Z0-9 _-]{1,30}",
        keep_val in "[a-z]{3,12}",
    ) {
        let emitted = format_yaml_scalar(&tricky_val);
        // Any YAML 1.1 boolean/leading-zero/number string must be quoted
        if matches!(tricky_val.to_ascii_lowercase().as_str(), "yes" | "no" | "on" | "off" | "y" | "n" | "true" | "false" | "null" | "~")
            || tricky_val.starts_with('0')
        {
            prop_assert!(emitted.starts_with('"') && emitted.ends_with('"'));
        }

        let base = format!(
            "---\n# {comment_txt}\nid: prop-1\ntitle: Prop Test\ntype: note\nkeep_me: {keep_val}\ntarget: initial\n---\n\n# Prop Test\n\nBody paragraph stays untouched.\n"
        );
        let patched = apply_patch_ops(
            &base,
            &[PatchOp::Set {
                field: "target".into(),
                value: serde_json::Value::String(tricky_val.clone()),
            }],
        )
        .unwrap();

        let expected_comment = format!("# {comment_txt}\n");
        let expected_keep = format!("keep_me: {keep_val}\n");
        prop_assert!(patched.content.contains(&expected_comment));
        prop_assert!(patched.content.contains(&expected_keep));
        prop_assert!(patched.content.ends_with("\n# Prop Test\n\nBody paragraph stays untouched.\n"));
        // Independent second YAML 1.2 parser oracle check (`yaml_rust2`)
        let fm_slice = &patched.content[patched.parsed.fm_content_start..patched.parsed.fm_content_end];
        prop_assert!(yaml_rust2::YamlLoader::load_from_str(fm_slice).is_ok());
        prop_assert_eq!(
            patched.parsed.fields.get("target").and_then(serde_json::Value::as_str),
            Some(tricky_val.as_str())
        );
    }
}

#[test]
fn parses_real_corpus_pyyaml_zero_indented_lists_and_stage0_plain_markdown() {
    let pyyaml_raw = concat!(
        "---\n",
        "title: Field Notes on *Feedback* & Control\n",
        "type: note\n",
        "tags:\n",
        "- cybernetics\n",
        "- ooda-loop\n",
        "summary: >\n",
        "  Folded summary mentioning *emphasis*, R&D, and [section 4] without alias errors.\n",
        "---\n\n",
        "# Field Notes\n\n",
        "Body text.\n",
    );
    let doc = parse_entry_lenient(pyyaml_raw, "field-notes-2026").unwrap();
    assert_eq!(
        doc.fields.get("id").and_then(serde_json::Value::as_str),
        Some("field-notes-2026")
    );
    let tags = doc
        .fields
        .get("tags")
        .and_then(serde_json::Value::as_array)
        .unwrap();
    assert_eq!(tags.len(), 2);

    // Surgical patch on PyYAML zero-indented list preserves preceding fields
    let patched = apply_patch_ops(
        pyyaml_raw,
        &[PatchOp::Append {
            field: "tags".into(),
            value: json!("systems"),
        }],
    )
    .unwrap();
    assert!(patched.changed);
    assert_eq!(
        patched
            .parsed
            .fields
            .get("tags")
            .and_then(serde_json::Value::as_array)
            .unwrap()
            .len(),
        3
    );

    // Stage-0 plain Markdown without frontmatter derives H1 title and stem ID
    let stage0 = "# Scratch Investigation Idea\n\nCheck [[adr-0005]] for details.\n";
    let s0_doc = parse_entry_lenient(stage0, "scratch-idea").unwrap();
    assert_eq!(
        s0_doc.fields.get("id").and_then(serde_json::Value::as_str),
        Some("scratch-idea")
    );
    assert_eq!(
        s0_doc
            .fields
            .get("title")
            .and_then(serde_json::Value::as_str),
        Some("Scratch Investigation Idea")
    );
    assert_eq!(s0_doc.wikilinks.len(), 1);
}
