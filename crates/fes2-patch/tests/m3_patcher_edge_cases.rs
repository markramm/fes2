#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_model::{MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, VerificationStatus};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, evaluate_verification, format_yaml_key,
    format_yaml_top_level_field, parse_entry,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn make_verif(target: &str, hash: String) -> MetaRecord {
    MetaRecord {
        id: "m-edge".into(),
        ts: Utc::now(),
        author: "verifier".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        value_hash: Some(hash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("src-1".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "verified".into(),
    }
}

fn parse_fm_yaml_oracle(raw: &str) -> serde_yaml::Value {
    let no_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = no_bom
        .strip_prefix("---\r\n")
        .or_else(|| no_bom.strip_prefix("---\n"))
        .unwrap();
    let fm_slice = after_open
        .split("\r\n---\r\n")
        .next()
        .and_then(|s| s.split("\n---\n").next())
        .unwrap();
    assert!(
        yaml_rust2::YamlLoader::load_from_str(fm_slice).is_ok(),
        "yaml_rust2 rejected frontmatter:\n{fm_slice}"
    );
    serde_yaml::from_str(fm_slice).unwrap()
}

fn assert_all_crlf(raw: &str) {
    let bytes = raw.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            assert!(
                idx > 0 && bytes[idx - 1] == b'\r',
                "found bare LF at byte {idx} in CRLF document:\n{raw:?}"
            );
        }
    }
}

#[test]
fn crlf_multiline_block_spans_and_reflow_hash_stability() {
    let crlf_doc = concat!(
        "\u{feff}---\r\n",
        "id: crlf-blocks\r\n",
        "title: CRLF Blocks\r\n",
        "type: note\r\n",
        "---\r\n\r\n",
        "## Findings\r\n",
        "First wrapped line\r\n",
        "second middle line with $10M\r\n",
        "third closing line. ^crlf-trail\r\n\r\n",
        "Standalone alpha line\r\n",
        "standalone beta line.\r\n",
        "^crlf-stand\r\n",
    );
    let lf_reflowed = concat!(
        "---\n",
        "id: crlf-blocks\n",
        "title: CRLF Blocks\n",
        "type: note\n",
        "---\n\n",
        "## Findings\n",
        "First wrapped line second middle line with $10M third closing line.\n",
        "^crlf-trail\n\n",
        "Standalone alpha line standalone beta line. ^crlf-stand\n",
    );

    let parsed_crlf = parse_entry(crlf_doc).unwrap();
    assert!(parsed_crlf.has_bom);
    assert_eq!(parsed_crlf.newline, "\r\n");
    assert_eq!(parsed_crlf.blocks.len(), 2);

    assert_eq!(parsed_crlf.blocks[0].id, "crlf-trail");
    assert_eq!(parsed_crlf.blocks[0].start_line, 8);
    assert_eq!(parsed_crlf.blocks[0].end_line, 10);
    assert_eq!(
        &crlf_doc[parsed_crlf.blocks[0].byte_start..parsed_crlf.blocks[0].byte_end],
        "First wrapped line\r\nsecond middle line with $10M\r\nthird closing line. ^crlf-trail\r\n"
    );

    assert_eq!(parsed_crlf.blocks[1].id, "crlf-stand");
    assert_eq!(parsed_crlf.blocks[1].start_line, 12);
    assert_eq!(parsed_crlf.blocks[1].end_line, 14);
    assert_eq!(
        &crlf_doc[parsed_crlf.blocks[1].byte_start..parsed_crlf.blocks[1].byte_end],
        "Standalone alpha line\r\nstandalone beta line.\r\n^crlf-stand\r\n"
    );

    let spans = parsed_crlf.span_infos();
    let trail_span = spans.iter().find(|s| s.selector == "^crlf-trail").unwrap();
    assert_eq!((trail_span.start_line, trail_span.end_line), (8, 10));

    // CRLF multi-line and LF single-line reflow hash identically.
    let parsed_lf = parse_entry(lf_reflowed).unwrap();
    let t_trail = MetaAnchorTarget::parse("block:^crlf-trail").unwrap();
    let t_stand = MetaAnchorTarget::parse("block:^crlf-stand").unwrap();
    let h_trail_crlf = compute_target_hash(&parsed_crlf, &t_trail, None).unwrap();
    let h_stand_crlf = compute_target_hash(&parsed_crlf, &t_stand, None).unwrap();
    assert_eq!(
        h_trail_crlf,
        compute_target_hash(&parsed_lf, &t_trail, None).unwrap()
    );
    assert_eq!(
        h_stand_crlf,
        compute_target_hash(&parsed_lf, &t_stand, None).unwrap()
    );

    // Middle-line edit in CRLF paragraph marks verification Stale.
    let rec_trail = make_verif("block:^crlf-trail", h_trail_crlf);
    let mutated = parse_entry(&crlf_doc.replace("$10M", "$11M")).unwrap();
    assert!(matches!(
        evaluate_verification(&mutated, &rec_trail),
        Some(VerificationStatus::Stale { .. })
    ));
}

#[test]
fn crlf_replace_block_normalizes_newlines_and_preserves_anchor_style() {
    let crlf_doc = concat!(
        "\u{feff}---\r\n",
        "id: crlf-blocks\r\n",
        "title: CRLF Blocks\r\n",
        "type: note\r\n",
        "---\r\n\r\n",
        "## Findings\r\n",
        "First wrapped line\r\n",
        "second middle line with $10M\r\n",
        "third closing line. ^crlf-trail\r\n\r\n",
        "Standalone alpha line\r\n",
        "standalone beta line.\r\n",
        "^crlf-stand\r\n",
    );

    let replaced = apply_patch_ops(
        crlf_doc,
        &[
            PatchOp::ReplaceBlock {
                block_id: "^crlf-trail".into(),
                content: "New line 1\nNew line 2".into(),
            },
            PatchOp::ReplaceBlock {
                block_id: "crlf-stand".into(),
                content: "Fresh stand 1\nFresh stand 2".into(),
            },
        ],
    )
    .unwrap();
    assert!(replaced.content.starts_with('\u{feff}'));
    assert_all_crlf(&replaced.content);
    assert!(replaced
        .content
        .contains("## Findings\r\nNew line 1\r\nNew line 2 ^crlf-trail\r\n\r\n"));
    assert!(replaced
        .content
        .contains("Fresh stand 1\r\nFresh stand 2\r\n^crlf-stand\r\n"));
    assert!(!replaced.content.contains("second middle line"));

    // Replacement content that already ends with the ^block-id does not duplicate it.
    let explicit_marker = apply_patch_ops(
        crlf_doc,
        &[PatchOp::ReplaceBlock {
            block_id: "crlf-trail".into(),
            content: "Already marked line 1\nAlready marked line 2 ^crlf-trail".into(),
        }],
    )
    .unwrap();
    assert_all_crlf(&explicit_marker.content);
    assert_eq!(explicit_marker.content.matches("^crlf-trail").count(), 1);
}

#[test]
fn crlf_column0_colon_comment_frontmatter_spans_stay_valid_and_crlf() {
    let raw = concat!(
        "\u{feff}---\r\n",
        "id: crlf-fm\r\n",
        "title: CRLF Frontmatter\r\n",
        "type: note\r\n",
        "tags: # keep header comment\r\n",
        "  - alpha\r\n",
        "# comment: colon inside CRLF list\r\n",
        "  - beta\r\n",
        "# comment: before status must survive\r\n",
        "status: draft # inline status note\r\n",
        "---\r\n\r\n",
        "# Body\r\n",
    );

    let appended = apply_patch_ops(
        raw,
        &[PatchOp::Append {
            field: "tags".into(),
            value: json!("gamma"),
        }],
    )
    .unwrap();
    assert!(appended.content.starts_with('\u{feff}'));
    assert_all_crlf(&appended.content);
    assert!(appended.content.contains(concat!(
        "tags: # keep header comment\r\n",
        "  - alpha\r\n",
        "# comment: colon inside CRLF list\r\n",
        "  - beta\r\n",
        "  - gamma\r\n",
        "# comment: before status must survive\r\n",
        "status: draft # inline status note\r\n",
    )));
    let oracle_app = parse_fm_yaml_oracle(&appended.content);
    assert_eq!(oracle_app["tags"].as_sequence().unwrap().len(), 3);

    let unset = apply_patch_ops(
        raw,
        &[PatchOp::Unset {
            field: "tags".into(),
        }],
    )
    .unwrap();
    assert!(unset.content.starts_with('\u{feff}'));
    assert_all_crlf(&unset.content);
    assert!(!unset.content.contains("- alpha"));
    assert!(!unset.content.contains("- beta"));
    assert!(unset.content.contains(
        "# comment: before status must survive\r\nstatus: draft # inline status note\r\n"
    ));
    let oracle_unset = parse_fm_yaml_oracle(&unset.content);
    assert!(oracle_unset.get("tags").is_none());
    assert_eq!(oracle_unset["status"].as_str(), Some("draft"));
}

#[test]
fn blockquotes_and_tables_multiline_block_spans_staleness_and_replace() {
    let raw = concat!(
        "---\n",
        "id: bq-tbl\n",
        "title: Blockquotes and Tables\n",
        "type: note\n",
        "---\n\n",
        "> Blockquote line one\n",
        "> Blockquote line two ^bq-trail\n\n",
        "> Quoted alpha\n",
        "> Quoted beta\n",
        "^bq-stand\n\n",
        "| Metric | Value |\n",
        "| --- | --- |\n",
        "| Revenue | $12M |\n",
        "| Margin | 18% | ^tbl-trail\n\n",
        "| Key | Count |\n",
        "| --- | --- |\n",
        "| Open | 4 |\n",
        "^tbl-stand\n",
    );

    let doc = parse_entry(raw).unwrap();
    let slice = |id: &str| {
        let b = doc.blocks.iter().find(|b| b.id == id).unwrap();
        &raw[b.byte_start..b.byte_end]
    };
    assert_eq!(
        slice("bq-trail"),
        "> Blockquote line one\n> Blockquote line two ^bq-trail\n"
    );
    assert_eq!(
        slice("bq-stand"),
        "> Quoted alpha\n> Quoted beta\n^bq-stand\n"
    );
    assert_eq!(
        slice("tbl-trail"),
        "| Metric | Value |\n| --- | --- |\n| Revenue | $12M |\n| Margin | 18% | ^tbl-trail\n"
    );
    assert_eq!(
        slice("tbl-stand"),
        "| Key | Count |\n| --- | --- |\n| Open | 4 |\n^tbl-stand\n"
    );

    // Editing a middle row in a table marks its block verification Stale.
    let tbl_target = MetaAnchorTarget::parse("block:^tbl-trail").unwrap();
    let tbl_verif = make_verif(
        "block:^tbl-trail",
        compute_target_hash(&doc, &tbl_target, None).unwrap(),
    );
    let edited_table = parse_entry(&raw.replace("$12M", "$14M")).unwrap();
    assert!(matches!(
        evaluate_verification(&edited_table, &tbl_verif),
        Some(VerificationStatus::Stale { .. })
    ));

    // Replacing a multi-line blockquote and table cleanly replaces every line of each block.
    let patched = apply_patch_ops(
        raw,
        &[
            PatchOp::ReplaceBlock {
                block_id: "bq-stand".into(),
                content: "> Updated quote line".into(),
            },
            PatchOp::ReplaceBlock {
                block_id: "tbl-stand".into(),
                content: "| Key | Count |\n| --- | --- |\n| Open | 9 |".into(),
            },
        ],
    )
    .unwrap();
    assert!(patched
        .content
        .contains("> Updated quote line\n^bq-stand\n"));
    assert!(!patched.content.contains("> Quoted alpha"));
    assert!(patched
        .content
        .contains("| Key | Count |\n| --- | --- |\n| Open | 9 |\n^tbl-stand\n"));
    assert!(!patched.content.contains("| Open | 4 |"));
}

#[test]
fn lists_code_blocks_and_thematic_breaks_trailing_vs_standalone_spans() {
    let raw = concat!(
        "---\n",
        "id: lists-code-hr\n",
        "title: Lists Code and HR\n",
        "type: note\n",
        "---\n\n",
        "1. First ordered item\n",
        "2. Second ordered item\n",
        "   wrapped ordered continuation ^ord-2\n\n",
        "* Star one\n",
        "* Star two\n",
        "^star-list\n\n",
        "```rust\n",
        "let x = 1;\n",
        "```\n",
        "^code-blk\n\n",
        "Above rule\n",
        "---\n",
        "Below rule line 1\n",
        "Below rule line 2 ^after-hr\n",
    );

    let doc = parse_entry(raw).unwrap();
    let ids: Vec<&str> = doc.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(ids, vec!["ord-2", "star-list", "code-blk", "after-hr"]);

    let slice = |id: &str| {
        let b = doc.blocks.iter().find(|b| b.id == id).unwrap();
        &raw[b.byte_start..b.byte_end]
    };
    assert_eq!(
        slice("ord-2"),
        "2. Second ordered item\n   wrapped ordered continuation ^ord-2\n"
    );
    assert_eq!(slice("star-list"), "* Star one\n* Star two\n^star-list\n");
    assert_eq!(slice("code-blk"), "```rust\nlet x = 1;\n```\n^code-blk\n");
    assert_eq!(
        slice("after-hr"),
        "Below rule line 1\nBelow rule line 2 ^after-hr\n"
    );
}

#[test]
fn inline_math_and_4backtick_tilde_nested_fences_edge_cases() {
    let raw = concat!(
        "---\n",
        "id: math-and-fences\n",
        "title: Math and Fences\n",
        "type: note\n",
        "---\n\n",
        "Inline math like x ^2 and 10 ^6 and 2^10 and $y^3$ and x ^-1 must not match.\n",
        "Also mid ^alpha beta is not a trailing marker, nor is ^12345 numeric-only.\n\n",
        "Valid alphanumeric-with-letter marker on line 1\n",
        "and line 2. ^2a_claim-1\n\n",
        "Inline triple-backtick ```not a fence``` still lets headings below parse:\n",
        "## Heading After Inline Triple Backticks\n\n",
        "````md\n",
        "## Fake 4-Backtick Heading\n",
        "Fake 4-backtick para ^fake-4bt\n",
        "```\n",
        "## Still Inside 4-Backtick\n",
        "^fake-4bt-stand\n",
        "```\n",
        "````\n\n",
        "~~~~yaml\n",
        "~~~\n",
        "## Fake 4-Tilde Heading\n",
        "Fake 4-tilde para ^fake-4t\n",
        "~~~\n",
        "~~~~not-closing\n",
        "## Still Inside 4-Tilde\n",
        "^fake-4t-stand\n",
        "~~~~~\n\n",
        "## Final Real Heading\n",
        "Final real block ^real-end\n",
    );

    let doc = parse_entry(raw).unwrap();
    let heading_titles: Vec<&str> = doc.headings.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(
        heading_titles,
        vec![
            "Heading After Inline Triple Backticks",
            "Final Real Heading"
        ]
    );
    let block_ids: Vec<&str> = doc.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(block_ids, vec!["2a_claim-1", "real-end"]);
}

#[test]
fn yaml_emitter_special_map_keys_and_nested_values_roundtrip_via_serde_yaml() {
    let base = "---\nid: special-keys\ntitle: Special Keys\ntype: note\n---\n\n# Body\n";
    let required_keys = [
        "a:b",
        "has # hash",
        "true",
        "yes",
        "null",
        " spaced ",
        "0123",
        "2026-01-01",
        "---",
        "...",
        "+plus",
        ".dot",
        "quote\"inside",
        "back\\slash",
    ];

    let mut obj = Map::new();
    for (idx, key) in required_keys.iter().enumerate() {
        obj.insert((*key).to_owned(), json!(format!("val-{idx}")));
    }
    // Also verify a nested object containing tricky keys serialized inline as JSON-valid YAML.
    obj.insert(
        "nested".to_owned(),
        json!({"a:b": "yes", "has # hash": "0123", "null": "2026-01-01"}),
    );

    let patched = apply_patch_ops(
        base,
        &[PatchOp::Set {
            field: "meta".into(),
            value: Value::Object(obj.clone()),
        }],
    )
    .unwrap();

    let oracle = parse_fm_yaml_oracle(&patched.content);
    let mapping = oracle["meta"].as_mapping().unwrap();
    assert_eq!(mapping.len(), required_keys.len() + 1);
    for (idx, key) in required_keys.iter().enumerate() {
        let yaml_key = serde_yaml::Value::String((*key).to_owned());
        assert_eq!(
            mapping.get(&yaml_key).and_then(serde_yaml::Value::as_str),
            Some(format!("val-{idx}").as_str()),
            "map key {key:?} did not round-trip as string key:\n{}",
            patched.content
        );
        // Independently verify format_yaml_top_level_field + format_yaml_key on each tricky key.
        let top_line = format_yaml_top_level_field(key, &json!("ok"), "\n", None);
        let parsed_top: serde_yaml::Value = serde_yaml::from_str(&top_line).unwrap();
        assert_eq!(
            parsed_top
                .as_mapping()
                .unwrap()
                .get(&yaml_key)
                .and_then(serde_yaml::Value::as_str),
            Some("ok"),
            "top-level key {key:?} failed round-trip: {top_line:?}"
        );
        assert!(format_yaml_key(key).starts_with('"'));
    }

    let nested = mapping
        .get(serde_yaml::Value::String("nested".into()))
        .unwrap()
        .as_mapping()
        .unwrap();
    assert_eq!(
        nested
            .get(serde_yaml::Value::String("a:b".into()))
            .and_then(serde_yaml::Value::as_str),
        Some("yes")
    );
    assert_eq!(
        nested
            .get(serde_yaml::Value::String("has # hash".into()))
            .and_then(serde_yaml::Value::as_str),
        Some("0123")
    );
    assert_eq!(patched.parsed.fields.get("meta"), Some(&Value::Object(obj)));
}

#[test]
fn append_preserves_4space_indent_comments_and_quotes_tricky_items() {
    let raw = concat!(
        "---\n",
        "id: indent4\n",
        "title: Four-Space List\n",
        "type: note\n",
        "tags: # header note\n",
        "    # leading comment inside 4-space list\n",
        "    - alpha # keep alpha note\n",
        "# col0: comment inside 4-space list\n",
        "    - beta\n",
        "    # trailing comment after list before status\n",
        "status: open\n",
        "---\n\n",
        "# Body\n",
    );

    // Appending an already-present value is a zero-byte no-op.
    let noop = apply_patch_ops(
        raw,
        &[PatchOp::Append {
            field: "tags".into(),
            value: json!("alpha"),
        }],
    )
    .unwrap();
    assert!(!noop.changed);
    assert_eq!(noop.content, raw);

    // Appending YAML-ambiguous scalars preserves 4-space indentation & all comments, and quotes items.
    let patched = apply_patch_ops(
        raw,
        &[
            PatchOp::Append {
                field: "tags".into(),
                value: json!("yes"),
            },
            PatchOp::Append {
                field: "tags".into(),
                value: json!("0123"),
            },
            PatchOp::Append {
                field: "tags".into(),
                value: json!("a: b # c"),
            },
        ],
    )
    .unwrap();

    assert!(patched.content.contains(concat!(
        "tags: # header note\n",
        "    # leading comment inside 4-space list\n",
        "    - alpha # keep alpha note\n",
        "# col0: comment inside 4-space list\n",
        "    - beta\n",
        "    - \"yes\"\n",
        "    - \"0123\"\n",
        "    - \"a: b # c\"\n",
        "    # trailing comment after list before status\n",
        "status: open\n",
    )));

    let oracle = parse_fm_yaml_oracle(&patched.content);
    let seq: Vec<&str> = oracle["tags"]
        .as_sequence()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(seq, vec!["alpha", "beta", "yes", "0123", "a: b # c"]);
}
