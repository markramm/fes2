#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_model::{MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, VerificationStatus};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, evaluate_verification, format_yaml_key, parse_entry,
};
use proptest::prelude::*;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

fn make_verif(target: &str, hash: String) -> MetaRecord {
    MetaRecord {
        id: "m-test".into(),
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
    let after_open = raw
        .strip_prefix("---\r\n")
        .or_else(|| raw.strip_prefix("---\n"))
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

#[test]
fn multiline_paragraph_block_spans_staleness_reflow_and_replace() {
    let original = concat!(
        "---\n",
        "id: multi-blk\n",
        "title: Multi-line Block\n",
        "type: note\n",
        "---\n\n",
        "## Evidence\n",
        "First line of the wrapped paragraph\n",
        "middle line citing $42M across 14 sites\n",
        "and closing line of the paragraph. ^para-1\n\n",
        "Standalone marker line one\n",
        "standalone marker line two with x ^2 and a^b math.\n",
        "^para-2\n\n",
        "Unanchored math line with x ^2\n",
        "and another with 10 ^6 and x ^-1 and mid ^foo bar.\n",
    );

    let doc = parse_entry(original).unwrap();
    assert_eq!(doc.blocks.len(), 2, "blocks: {:?}", doc.blocks);
    assert_eq!(doc.blocks[0].id, "para-1");
    assert_eq!(doc.blocks[0].start_line, 8);
    assert_eq!(doc.blocks[0].end_line, 10);
    assert_eq!(doc.blocks[1].id, "para-2");
    assert_eq!(doc.blocks[1].start_line, 12);
    assert_eq!(doc.blocks[1].end_line, 14);
    assert!(!original[doc.blocks[0].byte_start..doc.blocks[0].byte_end].contains("## Evidence"));

    let t1 = MetaAnchorTarget::parse("block:^para-1").unwrap();
    let t2 = MetaAnchorTarget::parse("block:^para-2").unwrap();
    let h1 = compute_target_hash(&doc, &t1, None).unwrap();
    let h2 = compute_target_hash(&doc, &t2, None).unwrap();
    let rec1 = make_verif("block:^para-1", h1.clone());
    let rec2 = make_verif("block:^para-2", h2.clone());

    // Reflowing hard line wraps (and switching trailing vs standalone marker) keeps hash identical.
    let reflowed = concat!(
        "---\n",
        "id: multi-blk\n",
        "title: Multi-line Block\n",
        "type: note\n",
        "---\n\n",
        "## Evidence\n",
        "First line of the wrapped paragraph middle line citing $42M across 14 sites and closing line of the paragraph.\n",
        "^para-1\n\n",
        "Standalone marker line one standalone marker line two with x ^2 and a^b math. ^para-2\n",
    );
    let reflowed_doc = parse_entry(reflowed).unwrap();
    assert_eq!(
        evaluate_verification(&reflowed_doc, &rec1),
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(
        evaluate_verification(&reflowed_doc, &rec2),
        Some(VerificationStatus::Fresh)
    );

    // Editing the middle line of para-1 marks para-1 Stale while para-2 stays Fresh.
    let mid_edited = original.replace("$42M", "$45M");
    let mid_doc = parse_entry(&mid_edited).unwrap();
    assert!(matches!(
        evaluate_verification(&mid_doc, &rec1),
        Some(VerificationStatus::Stale { .. })
    ));
    assert_eq!(
        evaluate_verification(&mid_doc, &rec2),
        Some(VerificationStatus::Fresh)
    );

    // Editing line 1 of standalone-marker para-2 marks para-2 Stale.
    let p2_edited = original.replace("line one", "line ONE");
    let p2_doc = parse_entry(&p2_edited).unwrap();
    assert!(matches!(
        evaluate_verification(&p2_doc, &rec2),
        Some(VerificationStatus::Stale { .. })
    ));

    // --replace-block replaces the ENTIRE multi-line paragraph cleanly.
    let replaced = apply_patch_ops(
        original,
        &[
            PatchOp::ReplaceBlock {
                block_id: "para-1".into(),
                content: "Single clean replacement paragraph.".into(),
            },
            PatchOp::ReplaceBlock {
                block_id: "para-2".into(),
                content: "Replaced standalone line A\nReplaced standalone line B".into(),
            },
        ],
    )
    .unwrap();
    assert!(replaced
        .content
        .contains("## Evidence\nSingle clean replacement paragraph. ^para-1\n\n"));
    assert!(!replaced
        .content
        .contains("First line of the wrapped paragraph"));
    assert!(!replaced.content.contains("middle line citing $42M"));
    assert!(replaced
        .content
        .contains("Replaced standalone line A\nReplaced standalone line B\n^para-2\n\n"));
    assert!(!replaced.content.contains("Standalone marker line one"));
}

#[test]
fn list_item_trailing_block_vs_whole_list_standalone_block() {
    let raw = concat!(
        "---\n",
        "id: list-blk\n",
        "title: List Blocks\n",
        "type: note\n",
        "---\n\n",
        "- Item one\n",
        "- Item two\n",
        "  wrapped continuation ^item-2\n\n",
        "- Alpha\n",
        "- Beta\n",
        "^whole-list\n",
    );
    let doc = parse_entry(raw).unwrap();
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(
        &raw[doc.blocks[0].byte_start..doc.blocks[0].byte_end],
        "- Item two\n  wrapped continuation ^item-2\n"
    );
    assert_eq!(
        &raw[doc.blocks[1].byte_start..doc.blocks[1].byte_end],
        "- Alpha\n- Beta\n^whole-list\n"
    );
}

#[test]
fn column0_comment_with_colon_inside_yaml_list_leaves_zero_orphans() {
    let raw = concat!(
        "---\n",
        "id: comment-colon\n",
        "title: Colon Comment Test\n",
        "type: note\n",
        "tags:\n",
        "  - alpha\n",
        "# comment: with colon inside indented list\n",
        "  - beta\n",
        "# comment: before status must survive\n",
        "status: draft\n",
        "meta:\n",
        "  one: 1\n",
        "# note: divider inside map\n",
        "  two: 2\n",
        "---\n\n",
        "# Body\n",
    );

    // 1. Unset tags removes both items cleanly without touching the comment above status.
    let unset = apply_patch_ops(
        raw,
        &[PatchOp::Unset {
            field: "tags".into(),
        }],
    )
    .unwrap();
    assert!(!unset.content.contains("- alpha"));
    assert!(!unset.content.contains("- beta"));
    assert!(unset
        .content
        .contains("# comment: before status must survive\nstatus: draft\n"));
    let oracle_unset = parse_fm_yaml_oracle(&unset.content);
    assert!(oracle_unset.get("tags").is_none());
    assert_eq!(oracle_unset["status"].as_str(), Some("draft"));

    // 2. Remove alpha leaves only beta (no duplicate/orphaned beta!).
    let removed = apply_patch_ops(
        raw,
        &[PatchOp::Remove {
            field: "tags".into(),
            value: json!("alpha"),
        }],
    )
    .unwrap();
    assert_eq!(removed.content.matches("beta").count(), 1);
    let oracle_rem = parse_fm_yaml_oracle(&removed.content);
    assert_eq!(oracle_rem["tags"].as_sequence().unwrap().len(), 1);
    assert_eq!(oracle_rem["tags"][0].as_str(), Some("beta"));

    // 3. Set tags replaces the entire list cleanly.
    let set = apply_patch_ops(
        raw,
        &[PatchOp::Set {
            field: "tags".into(),
            value: json!(["gamma"]),
        }],
    )
    .unwrap();
    assert!(!set.content.contains("- beta"));
    let oracle_set = parse_fm_yaml_oracle(&set.content);
    assert_eq!(oracle_set["tags"].as_sequence().unwrap().len(), 1);
    assert_eq!(oracle_set["tags"][0].as_str(), Some("gamma"));

    // 4. Unset meta removes both keys cleanly despite column-0 `# note: divider`.
    let unset_meta = apply_patch_ops(
        raw,
        &[PatchOp::Unset {
            field: "meta".into(),
        }],
    )
    .unwrap();
    assert!(!unset_meta.content.contains("two: 2"));
    let oracle_meta = parse_fm_yaml_oracle(&unset_meta.content);
    assert!(oracle_meta.get("meta").is_none());
}

#[test]
fn list_append_preserves_block_indentation_and_comments_byte_for_byte() {
    let raw = concat!(
        "---\n",
        "id: append-preserve\n",
        "title: Preserve List Formatting\n",
        "type: note\n",
        "tags: # keep header comment\n",
        "  # keep inner comment: with colon\n",
        "  - alpha # keep inline item comment\n",
        "  - beta\n",
        "# keep trailing comment: for status\n",
        "status: draft\n",
        "zero_list:\n",
        "- z1\n",
        "# zero-indent colon: comment\n",
        "- z2\n",
        "---\n\n",
        "# Body\n",
    );

    let patched = apply_patch_ops(
        raw,
        &[
            PatchOp::Append {
                field: "tags".into(),
                value: json!("gamma"),
            },
            PatchOp::Append {
                field: "zero_list".into(),
                value: json!("z3"),
            },
        ],
    )
    .unwrap();

    assert!(patched.content.contains(concat!(
        "tags: # keep header comment\n",
        "  # keep inner comment: with colon\n",
        "  - alpha # keep inline item comment\n",
        "  - beta\n",
        "  - gamma\n",
        "# keep trailing comment: for status\n",
        "status: draft\n",
    )));
    assert!(patched.content.contains(concat!(
        "zero_list:\n",
        "- z1\n",
        "# zero-indent colon: comment\n",
        "- z2\n",
        "- z3\n",
    )));

    let oracle = parse_fm_yaml_oracle(&patched.content);
    assert_eq!(oracle["tags"].as_sequence().unwrap().len(), 3);
    assert_eq!(oracle["zero_list"].as_sequence().unwrap().len(), 3);
}

#[test]
fn quotes_special_yaml_object_map_keys_and_roundtrips_via_serde_yaml() {
    let base = "---\nid: map-keys\ntitle: Map Keys\ntype: note\n---\n\n# Body\n";
    let tricky_keys = [
        "normal_key",
        "a:b",
        "a: b",
        "foo #bar",
        "#leading-hash",
        " leading",
        "trailing ",
        "has space",
        "true",
        "false",
        "yes",
        "no",
        "on",
        "off",
        "y",
        "n",
        "null",
        "~",
        "Yes",
        "TRUE",
        "0005",
        "42",
        "-1",
        "2026-12-16",
        "[bracket]",
        "{brace}",
        "a,b",
        "*alias",
        "&anchor",
        "?question",
        "!bang",
        "",
    ];

    let mut obj = Map::new();
    for (idx, k) in tricky_keys.iter().enumerate() {
        obj.insert((*k).to_owned(), json!(idx));
    }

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
    assert_eq!(mapping.len(), tricky_keys.len());
    for (idx, k) in tricky_keys.iter().enumerate() {
        let yaml_key = serde_yaml::Value::String((*k).to_owned());
        assert_eq!(
            mapping.get(&yaml_key).and_then(serde_yaml::Value::as_u64),
            Some(idx as u64),
            "key {k:?} failed to round-trip as YAML string; emitted:\n{}",
            patched.content
        );
    }
    assert_eq!(patched.parsed.fields.get("meta"), Some(&Value::Object(obj)));
}

#[test]
fn nested_and_mixed_fences_hide_headings_blocks_and_wikilinks() {
    let raw = concat!(
        "---\n",
        "id: fence-hardening\n",
        "title: Fence Hardening\n",
        "type: note\n",
        "---\n\n",
        "# Real Top Heading\n\n",
        "````markdown\n",
        "```rust\n",
        "## Fake Heading 1\n",
        "Fake block one. ^fake-1\n",
        "See [[fake-link-1]].\n",
        "```\n",
        "Still inside 4-backtick fence!\n",
        "## Fake Heading 2\n",
        "Fake block two. ^fake-2\n",
        "See [[fake-link-2]].\n",
        "````   \t\n\n",
        "~~~\n",
        "```\n",
        "## Fake Heading 3\n",
        "Fake block three. ^fake-3\n",
        "```\n",
        "~~~not-closing\n",
        "## Fake Heading 4\n",
        "Fake block four. ^fake-4\n",
        "~~~~\n\n",
        "## Real Second Heading\n\n",
        "Real paragraph line 1\n",
        "Real paragraph line 2 with [[real-link]]. ^real-blk\n",
    );

    let doc = parse_entry(raw).unwrap();
    let heading_titles: Vec<&str> = doc.headings.iter().map(|h| h.title.as_str()).collect();
    assert_eq!(
        heading_titles,
        vec!["Real Top Heading", "Real Second Heading"]
    );
    let block_ids: Vec<&str> = doc.blocks.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(block_ids, vec!["real-blk"]);
    let links: Vec<&str> = doc.wikilinks.iter().map(|w| w.target_id.as_str()).collect();
    assert_eq!(links, vec!["real-link"]);
}

proptest! {
    #[test]
    fn proptest_multiline_block_reflow_preserves_hash_and_middle_edit_marks_stale(
        w1 in "[a-zA-Z]{3,12}",
        w2 in "[a-zA-Z]{3,12}",
        w3 in "[a-zA-Z]{3,12}",
        standalone in any::<bool>(),
    ) {
        let marker_sep = if standalone { "\n" } else { " " };
        let wrapped = format!(
            "---\nid: p-blk\ntitle: P\ntype: note\n---\n\n{w1}\n{w2}\n{w3}{marker_sep}^blk-a\n"
        );
        let single_line = format!(
            "---\nid: p-blk\ntitle: P\ntype: note\n---\n\n{w1} {w2} {w3} ^blk-a\n"
        );
        let d_wrap = parse_entry(&wrapped).unwrap();
        let d_single = parse_entry(&single_line).unwrap();
        let target = MetaAnchorTarget::parse("block:^blk-a").unwrap();
        let h_wrap = compute_target_hash(&d_wrap, &target, None).unwrap();
        let h_single = compute_target_hash(&d_single, &target, None).unwrap();
        prop_assert_eq!(&h_wrap, &h_single);

        let rec = make_verif("block:^blk-a", h_wrap);
        let mutated = format!(
            "---\nid: p-blk\ntitle: P\ntype: note\n---\n\n{w1}\n{w2}X\n{w3}{marker_sep}^blk-a\n"
        );
        let d_mut = parse_entry(&mutated).unwrap();
        let is_stale = matches!(
            evaluate_verification(&d_mut, &rec),
            Some(VerificationStatus::Stale { .. })
        );
        prop_assert!(is_stale);

        let replaced = apply_patch_ops(
            &wrapped,
            &[PatchOp::ReplaceBlock {
                block_id: "blk-a".into(),
                content: "fresh replacement".into(),
            }],
        )
        .unwrap();
        let old_mid_line = format!("\n{w2}\n");
        prop_assert!(!replaced.content.contains(&old_mid_line));
        prop_assert!(replaced.content.contains("fresh replacement"));
        prop_assert!(replaced.content.contains("^blk-a"));
    }

    #[test]
    fn proptest_column0_colon_comment_inside_yaml_list_never_orphans_bytes(
        a in "[a-z]{3,10}",
        b in "[a-z]{3,10}",
        c in "[a-z]{3,10}",
        comment_lhs in "[a-z]{2,8}",
        comment_rhs in "[a-z]{2,8}",
    ) {
        prop_assume!(a != b && b != c && a != c);
        let raw = format!(
            "---\nid: p-col\ntitle: P\ntype: note\ntags:\n  - {a}\n# {comment_lhs}: {comment_rhs}\n  - {b}\n# keep: me\nstatus: draft\n---\n\n# Body\n"
        );
        let unset = apply_patch_ops(&raw, &[PatchOp::Unset { field: "tags".into() }]).unwrap();
        let oracle_unset = parse_fm_yaml_oracle(&unset.content);
        prop_assert!(oracle_unset.get("tags").is_none());
        prop_assert_eq!(oracle_unset["status"].as_str(), Some("draft"));
        prop_assert!(unset.content.contains("# keep: me\nstatus: draft\n"));

        let appended = apply_patch_ops(
            &raw,
            &[PatchOp::Append {
                field: "tags".into(),
                value: json!(c),
            }],
        )
        .unwrap();
        let oracle_app = parse_fm_yaml_oracle(&appended.content);
        let seq = oracle_app["tags"].as_sequence().unwrap();
        prop_assert_eq!(seq.len(), 3);
        let expected_comment = format!("# {comment_lhs}: {comment_rhs}\n");
        prop_assert!(appended.content.contains(&expected_comment));
        prop_assert!(appended.content.contains("# keep: me\nstatus: draft\n"));
    }

    #[test]
    fn proptest_object_map_keys_roundtrip_as_yaml_strings(
        raw_key in prop_oneof![
            Just("true".to_owned()),
            Just("false".to_owned()),
            Just("yes".to_owned()),
            Just("no".to_owned()),
            Just("on".to_owned()),
            Just("off".to_owned()),
            Just("null".to_owned()),
            Just("~".to_owned()),
            Just("a: b".to_owned()),
            Just("x #y".to_owned()),
            Just(" lead ".to_owned()),
            "[a-zA-Z0-9 _:#.,-]{0,24}",
        ]
    ) {
        let base = "---\nid: p-key\ntitle: P\ntype: note\n---\n\n# Body\n";
        let mut obj = Map::new();
        obj.insert(raw_key.clone(), json!("ok"));
        let patched = apply_patch_ops(
            base,
            &[PatchOp::Set {
                field: "meta".into(),
                value: Value::Object(obj),
            }],
        )
        .unwrap();
        let oracle = parse_fm_yaml_oracle(&patched.content);
        let map = oracle["meta"].as_mapping().unwrap();
        prop_assert_eq!(
            map.get(serde_yaml::Value::String(raw_key.clone()))
                .and_then(serde_yaml::Value::as_str),
            Some("ok")
        );
        // Verify format_yaml_key itself always produces a parseable YAML mapping key.
        let rendered_line = format!("{}: 1\n", format_yaml_key(&raw_key));
        let single_map: serde_yaml::Value = serde_yaml::from_str(&rendered_line).unwrap();
        prop_assert!(single_map
            .as_mapping()
            .unwrap()
            .contains_key(serde_yaml::Value::String(raw_key)));
    }
}
