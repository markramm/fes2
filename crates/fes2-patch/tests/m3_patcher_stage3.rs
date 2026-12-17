#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_model::{ErrorCode, MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, VerificationStatus};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, evaluate_verification, format_yaml_key,
    format_yaml_scalar, parse_entry, qualify_bare_wikilinks, WikilinkResolution,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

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

fn make_verif(target: &str, hash: String) -> MetaRecord {
    MetaRecord {
        id: "m-s3".into(),
        ts: Utc::now(),
        author: "verifier".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        value_hash: Some(hash),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("src-s3".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "verified".into(),
    }
}

#[test]
fn nested_block_scalar_hash_lines_survive_append_set_and_unset() {
    let raw = concat!(
        "---\n",
        "id: nested-bs\n",
        "title: Nested Block Scalar\n",
        "type: note\n",
        "notes:\n",
        "  - |\n",
        "    line 1\n",
        "    # hash line inside list block scalar\n",
        "meta:\n",
        "  script: |-\n",
        "    echo hi\n",
        "    # hash line inside map block scalar\n",
        "zero_bs:\n",
        "- |\n",
        "  z line 1\n",
        "  # zero-indent list block scalar hash\n",
        "# trailing comment before status\n",
        "status: draft\n",
        "---\n\n",
        "# Body\n",
    );

    let appended = apply_patch_ops(
        raw,
        &[
            PatchOp::Append {
                field: "notes".into(),
                value: json!("second"),
            },
            PatchOp::Append {
                field: "zero_bs".into(),
                value: json!("z2"),
            },
        ],
    )
    .unwrap();
    let oracle_app = parse_fm_yaml_oracle(&appended.content);
    let notes_seq = oracle_app["notes"].as_sequence().unwrap();
    assert_eq!(notes_seq.len(), 2);
    assert!(notes_seq[0]
        .as_str()
        .unwrap()
        .contains("# hash line inside list block scalar"));
    assert_eq!(notes_seq[1].as_str(), Some("second"));
    let zero_seq = oracle_app["zero_bs"].as_sequence().unwrap();
    assert_eq!(zero_seq.len(), 2);
    assert!(zero_seq[0]
        .as_str()
        .unwrap()
        .contains("# zero-indent list block scalar hash"));
    assert_eq!(zero_seq[1].as_str(), Some("z2"));
    assert!(appended
        .content
        .contains("# trailing comment before status\nstatus: draft\n"));

    let unset = apply_patch_ops(
        raw,
        &[
            PatchOp::Unset {
                field: "notes".into(),
            },
            PatchOp::Unset {
                field: "meta".into(),
            },
            PatchOp::Unset {
                field: "zero_bs".into(),
            },
        ],
    )
    .unwrap();
    assert!(!unset.content.contains("# hash line inside"));
    assert!(!unset.content.contains("# zero-indent list"));
    assert!(unset
        .content
        .contains("# trailing comment before status\nstatus: draft\n"));
    let oracle_unset = parse_fm_yaml_oracle(&unset.content);
    assert!(oracle_unset.get("notes").is_none());
    assert!(oracle_unset.get("meta").is_none());
    assert!(oracle_unset.get("zero_bs").is_none());
    assert_eq!(oracle_unset["status"].as_str(), Some("draft"));
}

#[test]
fn multiline_flow_collections_and_quoted_scalars_keep_colon_lines_in_span() {
    let raw = concat!(
        "---\n",
        "id: flow-quote\n",
        "title: Don't break [draft or 5\" screen\n",
        "type: note\n",
        "tags: [\n",
        "alpha,\n",
        "\"has: colon and ] bracket\",\n",
        "beta\n",
        "]\n",
        "meta: {\n",
        "a: 1,\n",
        "b: 2\n",
        "}\n",
        "dq: \"first line\n",
        "fake_key: not a top-level key\n",
        "# hash inside double quotes\"\n",
        "sq: 'single first\n",
        "other_fake: still inside single\n",
        "escaped ''quote'' end'\n",
        "status: draft\n",
        "---\n\n",
        "# Body\n",
    );

    let parsed = parse_entry(raw).unwrap();
    let keys: Vec<&str> = parsed.key_spans.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(
        keys,
        vec!["id", "title", "type", "tags", "meta", "dq", "sq", "status"]
    );

    let cleaned = apply_patch_ops(
        raw,
        &[
            PatchOp::Unset {
                field: "tags".into(),
            },
            PatchOp::Unset {
                field: "meta".into(),
            },
            PatchOp::Unset { field: "dq".into() },
            PatchOp::Unset { field: "sq".into() },
            PatchOp::Set {
                field: "status".into(),
                value: json!("done"),
            },
        ],
    )
    .unwrap();
    let oracle = parse_fm_yaml_oracle(&cleaned.content);
    assert_eq!(
        oracle["title"].as_str(),
        Some("Don't break [draft or 5\" screen")
    );
    assert_eq!(oracle["status"].as_str(), Some("done"));
    assert!(oracle.get("tags").is_none());
    assert!(oracle.get("meta").is_none());
    assert!(oracle.get("dq").is_none());
    assert!(oracle.get("sq").is_none());
    assert!(!cleaned.content.contains("fake_key"));
    assert!(!cleaned.content.contains("other_fake"));
}

#[test]
fn yaml_emitter_quotes_merge_equals_doc_markers_underscores_short_dates_and_unicode_seps() {
    let cases = [
        "<<",
        "=",
        "---",
        "...",
        "1_000",
        "+1_000",
        "+0x10",
        "2026-1-5",
        "line\u{2028}sep",
        "para\u{2029}sep",
    ];
    for val in cases {
        let scalar = format_yaml_scalar(val);
        assert!(
            scalar.starts_with('"') && scalar.ends_with('"'),
            "scalar {val:?} was not double-quoted: {scalar}"
        );
        let key = format_yaml_key(val);
        assert!(
            key.starts_with('"') && key.ends_with('"'),
            "key {val:?} was not double-quoted: {key}"
        );
        assert!(!scalar.contains('\u{2028}') && !scalar.contains('\u{2029}'));
        assert!(!key.contains('\u{2028}') && !key.contains('\u{2029}'));
    }

    let base = "---\nid: yaml-hard\ntitle: YAML Hard\ntype: note\n---\n\n# Body\n";
    let mut obj = Map::new();
    for (idx, val) in cases.iter().enumerate() {
        obj.insert((*val).to_owned(), json!(val));
        let single = apply_patch_ops(
            base,
            &[PatchOp::Set {
                field: format!("f{idx}"),
                value: json!(val),
            }],
        )
        .unwrap();
        let oracle = parse_fm_yaml_oracle(&single.content);
        assert_eq!(oracle[format!("f{idx}")].as_str(), Some(*val));
    }

    let patched_map = apply_patch_ops(
        base,
        &[PatchOp::Set {
            field: "tricky".into(),
            value: Value::Object(obj),
        }],
    )
    .unwrap();
    let oracle_map = parse_fm_yaml_oracle(&patched_map.content);
    let mapping = oracle_map["tricky"].as_mapping().unwrap();
    for val in cases {
        assert_eq!(
            mapping
                .get(serde_yaml::Value::String(val.to_owned()))
                .and_then(serde_yaml::Value::as_str),
            Some(val),
            "map entry {val:?} failed roundtrip:\n{}",
            patched_map.content
        );
    }
}

#[test]
fn html_comments_do_not_bleed_into_block_spans_or_wikilinks() {
    let raw = concat!(
        "---\n",
        "id: html-comm\n",
        "title: HTML Comments\n",
        "type: note\n",
        "---\n\n",
        "<!-- single-line editorial comment -->\n",
        "First real line\n",
        "Second real line. ^real-1\n\n",
        "<!--\n",
        "## Fake Heading Inside Comment\n",
        "Ignored [[beta-only]] and fake ^fake-1\n",
        "-->\n",
        "Paragraph after multiline comment with [[beta-only]]. ^real-2\n",
    );

    let doc = parse_entry(raw).unwrap();
    assert!(doc.headings.is_empty());
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(
        &raw[doc.blocks[0].byte_start..doc.blocks[0].byte_end],
        "First real line\nSecond real line. ^real-1\n"
    );
    assert_eq!(
        &raw[doc.blocks[1].byte_start..doc.blocks[1].byte_end],
        "Paragraph after multiline comment with [[beta-only]]. ^real-2\n"
    );

    let replaced = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceBlock {
            block_id: "real-1".into(),
            content: "Cleanly replaced.".into(),
        }],
    )
    .unwrap();
    assert!(replaced
        .content
        .contains("<!-- single-line editorial comment -->\nCleanly replaced. ^real-1\n"));

    let qual = qualify_bare_wikilinks(raw, |t| {
        if t == "beta-only" {
            WikilinkResolution::Qualify {
                target_kb: "beta".into(),
                target_id: "beta-only".into(),
            }
        } else {
            WikilinkResolution::KeepInScope
        }
    });
    assert_eq!(qual.rewrites.len(), 1);
    assert!(qual
        .content
        .contains("Ignored [[beta-only]] and fake ^fake-1\n"));
    assert!(qual
        .content
        .contains("Paragraph after multiline comment with [[beta:beta-only]]. ^real-2\n"));
}

#[test]
fn blockquote_standalone_marker_hash_parity_and_replace_block() {
    let standalone_q = concat!(
        "---\n",
        "id: bq-test\n",
        "title: Blockquote\n",
        "type: note\n",
        "---\n\n",
        "> Quote line one\n",
        "> Quote line two\n",
        "> ^q1\n",
    );
    let trailing_q = concat!(
        "---\n",
        "id: bq-test\n",
        "title: Blockquote\n",
        "type: note\n",
        "---\n\n",
        "> Quote line one\n",
        "> Quote line two ^q1\n",
    );
    let d1 = parse_entry(standalone_q).unwrap();
    let d2 = parse_entry(trailing_q).unwrap();
    let target = MetaAnchorTarget::parse("block:^q1").unwrap();
    assert_eq!(
        compute_target_hash(&d1, &target, None).unwrap(),
        compute_target_hash(&d2, &target, None).unwrap()
    );

    let replaced_q = apply_patch_ops(
        standalone_q,
        &[PatchOp::ReplaceBlock {
            block_id: "q1".into(),
            content: "> Updated line A\n> Updated line B".into(),
        }],
    )
    .unwrap();
    assert!(replaced_q
        .content
        .ends_with("> Updated line A\n> Updated line B\n> ^q1\n"));

    let replaced_prose = apply_patch_ops(
        standalone_q,
        &[PatchOp::ReplaceBlock {
            block_id: "q1".into(),
            content: "Plain prose replacement.".into(),
        }],
    )
    .unwrap();
    assert!(replaced_prose
        .content
        .ends_with("Plain prose replacement.\n^q1\n"));
}

#[test]
fn duplicate_block_id_is_rejected_with_colliding_line_numbers() {
    let raw = concat!(
        "---\n",
        "id: dup-blk\n",
        "title: Dup Block\n",
        "type: note\n",
        "---\n\n",
        "First paragraph. ^dup\n\n",
        "Second paragraph\n",
        "continues here. ^dup\n",
    );
    let doc = parse_entry(raw).unwrap();
    let hash_err = compute_target_hash(&doc, &MetaAnchorTarget::parse("block:^dup").unwrap(), None)
        .unwrap_err();
    assert_eq!(hash_err.code, ErrorCode::ValidationFailed);
    assert!(hash_err.message.contains("line 7"), "{}", hash_err.message);
    assert!(
        hash_err.message.contains("lines 9-10"),
        "{}",
        hash_err.message
    );

    let rec = make_verif("block:^dup", "blake3:old".into());
    assert!(matches!(
        evaluate_verification(&doc, &rec),
        Some(VerificationStatus::Stale { .. })
    ));

    let patch_err = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceBlock {
            block_id: "dup".into(),
            content: "Replacement".into(),
        }],
    )
    .unwrap_err();
    assert_eq!(patch_err.code, ErrorCode::ValidationFailed);
    assert!(patch_err.message.contains("line 7"));
    assert!(patch_err.message.contains("lines 9-10"));
}

#[test]
fn replace_block_whitespace_only_fenced_payload_and_crlf_section_parity() {
    let raw = concat!(
        "---\r\n",
        "id: crlf-sec\r\n",
        "title: CRLF Sections\r\n",
        "type: note\r\n",
        "---\r\n\r\n",
        "## Summary\r\n\r\n",
        "Old summary.\r\n\r\n",
        "## Code\r\n\r\n",
        "Old block. ^code-1\r\n\r\n",
        "Another block. ^ws-1\r\n",
    );

    let patched = apply_patch_ops(
        raw,
        &[
            PatchOp::ReplaceSection {
                heading: "Summary".into(),
                content: "Line A\nLine B".into(),
            },
            PatchOp::AppendSection {
                heading: "Summary".into(),
                content: "Line C\nLine D".into(),
            },
            PatchOp::ReplaceBlock {
                block_id: "code-1".into(),
                content: "```rust\nfn main() {}\n```".into(),
            },
            PatchOp::ReplaceBlock {
                block_id: "ws-1".into(),
                content: "    ".into(),
            },
        ],
    )
    .unwrap();

    // Zero bare LF bytes anywhere in CRLF file.
    assert!(
        !patched.content.replace("\r\n", "").contains('\n'),
        "found bare LF in CRLF file:\n{:?}",
        patched.content
    );
    assert!(patched
        .content
        .contains("```rust\r\nfn main() {}\r\n```\r\n^code-1\r\n"));
    assert!(patched.content.contains("\r\n^ws-1\r\n"));
    assert!(!patched.content.contains("    ^ws-1"));
    assert!(patched
        .content
        .contains("Line A\r\nLine B\r\nLine C\r\nLine D\r\n\r\n"));
}

#[test]
fn indented_atx_heading_and_commonmark_ordered_list_paragraph_interruption() {
    let raw = concat!(
        "---\n",
        "id: cm-rules\n",
        "title: CommonMark Rules\n",
        "type: note\n",
        "---\n\n",
        "  ## Indented Heading\n",
        "This happened in\n",
        "2024. The budget doubled. ^yr-1\n\n",
        "Intro line\n",
        "1. First ordered item ^ord-1\n",
    );
    let doc = parse_entry(raw).unwrap();
    assert_eq!(doc.headings.len(), 1);
    assert_eq!(doc.headings[0].title, "Indented Heading");
    assert_eq!(doc.blocks.len(), 2);
    assert_eq!(
        &raw[doc.blocks[0].byte_start..doc.blocks[0].byte_end],
        "This happened in\n2024. The budget doubled. ^yr-1\n"
    );
    assert_eq!(
        &raw[doc.blocks[1].byte_start..doc.blocks[1].byte_end],
        "1. First ordered item ^ord-1\n"
    );
}

#[test]
fn surgical_remove_preserves_block_list_comments_and_indentation() {
    let raw = concat!(
        "---\n",
        "id: surgical-rem\n",
        "title: Surgical Remove\n",
        "type: note\n",
        "tags: # header comment\n",
        "  # interior comment: with colon\n",
        "  - alpha # keep alpha note\n",
        "  - beta # drop beta\n",
        "  - gamma # keep gamma note\n",
        "# trailing comment before zero_list\n",
        "zero_list:\n",
        "- z1 # keep z1\n",
        "- z2\n",
        "four_list:\n",
        "    - f1\n",
        "    - f2 # keep f2\n",
        "flow_list: [x, y]\n",
        "---\n\n",
        "# Body\n",
    );

    let patched = apply_patch_ops(
        raw,
        &[
            PatchOp::Remove {
                field: "tags".into(),
                value: json!("beta"),
            },
            PatchOp::Remove {
                field: "zero_list".into(),
                value: json!("z2"),
            },
            PatchOp::Remove {
                field: "four_list".into(),
                value: json!("f1"),
            },
            PatchOp::Remove {
                field: "flow_list".into(),
                value: json!("x"),
            },
        ],
    )
    .unwrap();

    assert!(patched.content.contains(concat!(
        "tags: # header comment\n",
        "  # interior comment: with colon\n",
        "  - alpha # keep alpha note\n",
        "  - gamma # keep gamma note\n",
        "# trailing comment before zero_list\n",
        "zero_list:\n",
        "- z1 # keep z1\n",
        "four_list:\n",
        "    - f2 # keep f2\n",
    )));
    let oracle = parse_fm_yaml_oracle(&patched.content);
    assert_eq!(oracle["tags"].as_sequence().unwrap().len(), 2);
    assert_eq!(oracle["zero_list"].as_sequence().unwrap().len(), 1);
    assert_eq!(oracle["four_list"].as_sequence().unwrap().len(), 1);
    assert_eq!(oracle["flow_list"].as_sequence().unwrap().len(), 1);
    assert_eq!(oracle["flow_list"][0].as_str(), Some("y"));
}
