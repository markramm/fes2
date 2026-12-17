use chrono::Utc;
use fes2_model::{ErrorCode, MetaAnchorTarget, MetaKind, MetaRecord, PatchOp, VerificationStatus};
use fes2_patch::{
    apply_patch_ops, compute_target_hash, evaluate_verification, format_yaml_scalar, parse_entry,
    parse_entry_lenient, verify_untouched_frontmatter_keys,
};
use proptest::prelude::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;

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

    let make_rec = |target: &str, hash: String, q: Option<&str>| {
        let mut r = MetaRecord::simple(
            "m1".into(),
            Utc::now(),
            "verifier-agent".into(),
            MetaKind::Verification,
            "Checked against signed PDF.".into(),
        );
        r.target = target.into();
        r.quote = q.map(str::to_owned);
        r.value_hash = Some(hash);
        r.source_ref = Some("mod-p0004.pdf#p2".into());
        r.verdict = Some("verified".into());
        r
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

#[test]
fn post_patch_oracle_rejects_mutated_dropped_or_spurious_untouched_keys() {
    let before = BTreeMap::from([
        ("id".to_owned(), json!("e-1")),
        ("title".to_owned(), json!("Title")),
        ("tags".to_owned(), json!(["a", "b"])),
        ("meta".to_owned(), json!({"owner": "alice", "n": 3})),
    ]);
    let ops = [PatchOp::Set {
        field: "title".into(),
        value: json!("Updated"),
    }];

    // Clean post-patch map passes
    let mut ok_after = before.clone();
    ok_after.insert("title".to_owned(), json!("Updated"));
    verify_untouched_frontmatter_keys(&before, &ok_after, &ops).unwrap();

    // Mutated untouched map key fails closed
    let mut mutated = ok_after.clone();
    mutated.insert("meta".to_owned(), json!({"owner": "mallory", "n": 3}));
    let err_mut = verify_untouched_frontmatter_keys(&before, &mutated, &ops).unwrap_err();
    assert_eq!(err_mut.code, ErrorCode::ValidationFailed);
    assert!(err_mut.message.contains("meta"));

    // Dropped untouched list key fails closed
    let mut dropped = ok_after.clone();
    dropped.remove("tags");
    let err_drop = verify_untouched_frontmatter_keys(&before, &dropped, &ops).unwrap_err();
    assert_eq!(err_drop.code, ErrorCode::ValidationFailed);
    assert!(err_drop.message.contains("tags"));

    // Spurious extra key fails closed
    let mut spurious = ok_after;
    spurious.insert("ghost".to_owned(), json!(true));
    let err_extra = verify_untouched_frontmatter_keys(&before, &spurious, &ops).unwrap_err();
    assert_eq!(err_extra.code, ErrorCode::ValidationFailed);
    assert!(err_extra.message.contains("ghost"));
}

fn arb_yaml_token() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("yes".to_owned()),
        Just("no".to_owned()),
        Just("0007".to_owned()),
        Just("2026-12-17".to_owned()),
        Just("a: b # c".to_owned()),
        "[a-z][a-z0-9_-]{1,14}",
    ]
}

fn arb_nested_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        arb_yaml_token().prop_map(Value::String),
        any::<bool>().prop_map(Value::Bool),
        (-500i64..500i64).prop_map(|n| json!(n)),
    ];
    prop_oneof![
        prop::collection::vec(leaf.clone(), 0..4).prop_map(Value::Array),
        prop::collection::btree_map("[a-z][a-z0-9_]{1,8}", leaf.clone(), 1..4)
            .prop_map(|m| Value::Object(m.into_iter().collect())),
        prop::collection::vec(
            prop::collection::btree_map("[a-z][a-z0-9_]{1,6}", leaf, 1..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
            1..3,
        )
        .prop_map(Value::Array),
    ]
}

fn yaml_rust_lookup<'a>(doc: &'a yaml_rust2::Yaml, key: &str) -> Option<&'a yaml_rust2::Yaml> {
    doc.as_hash()
        .and_then(|h| h.get(&yaml_rust2::Yaml::String(key.to_owned())))
}

struct NestedDocInputs<'a> {
    block_items: &'a [String],
    flow_items: &'a [String],
    map_k1: &'a str,
    map_v1: &'a str,
    map_num: i64,
    ml_line1: &'a str,
    ml_line2: &'a str,
    comment_a: &'a str,
    comment_b: &'a str,
    zero_indent_list: bool,
}

fn render_nested_yaml_doc(inp: &NestedDocInputs<'_>) -> String {
    let indent = if inp.zero_indent_list { "" } else { "  " };
    let block_seq: String = inp
        .block_items
        .iter()
        .map(|s| format!("{indent}- {}\n", format_yaml_scalar(s)))
        .collect();
    let flow_seq = inp
        .flow_items
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(",\n  ");
    format!(
        concat!(
            "---\n",
            "# {ca}\n",
            "id: nested-prop\n",
            "title: Nested Oracle\n",
            "type: note\n",
            "untouched_block_list:\n",
            "{bseq}",
            "untouched_flow_list: [\n",
            "  {fseq}\n",
            "  ]\n",
            "target:\n",
            "  old_key: old_val\n",
            "  old_list:\n",
            "    - item_one\n",
            "ml_target: |\n",
            "  first old line\n",
            "  nested_colon: still_scalar\n",
            "flow_target: [\"keep-flow\", \"drop-flow\"]\n",
            "drop_map:\n",
            "  nested: true\n",
            "  items: [1, 2]\n",
            "# {cb}\n",
            "untouched_map:\n",
            "  {mk1}: {mv1}\n",
            "  nested_arr:\n",
            "    - name: alpha\n",
            "      count: {mnum}\n",
            "  note: |\n",
            "    {ml1}\n",
            "    key_inside_block: not_a_top_key\n",
            "    {ml2}\n",
            "tags:\n",
            "  - base-tag\n",
            "  - drop-tag\n",
            "---\n\n",
            "# Nested Oracle\n\n",
            "Body stays verbatim.\n"
        ),
        ca = inp.comment_a,
        bseq = block_seq,
        fseq = flow_seq,
        cb = inp.comment_b,
        mk1 = inp.map_k1,
        mv1 = format_yaml_scalar(inp.map_v1),
        mnum = inp.map_num,
        ml1 = inp.ml_line1,
        ml2 = inp.ml_line2,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    #[test]
    fn proptest_nested_lists_maps_flow_multiline_and_comments_preserve_untouched_semantics(
        block_items in prop::collection::vec(arb_yaml_token(), 1..4),
        flow_items in prop::collection::vec("[a-z][a-z0-9_-]{1,10}", 1..4),
        map_k1 in "[a-z][a-z0-9_]{1,8}",
        map_v1 in arb_yaml_token(),
        map_num in 0i64..1000i64,
        ml_line1 in "[a-zA-Z0-9_.-][a-zA-Z0-9 _.-]{2,23}",
        ml_line2 in "[a-zA-Z0-9_.-][a-zA-Z0-9 _.-]{2,23}",
        comment_a in "[a-zA-Z0-9 _-]{2,20}",
        comment_b in "[a-zA-Z0-9 _-]{2,20}",
        new_target in arb_nested_value(),
        append_tag in "[a-z][a-z0-9_-]{2,10}",
        zero_indent_list in any::<bool>(),
    ) {
        let base = render_nested_yaml_doc(&NestedDocInputs {
            block_items: &block_items,
            flow_items: &flow_items,
            map_k1: &map_k1,
            map_v1: &map_v1,
            map_num,
            ml_line1: &ml_line1,
            ml_line2: &ml_line2,
            comment_a: &comment_a,
            comment_b: &comment_b,
            zero_indent_list,
        });
        let before = parse_entry(&base).unwrap();
        let before_fm = &base[before.fm_content_start..before.fm_content_end];
        let before_yaml2 = &yaml_rust2::YamlLoader::load_from_str(before_fm).unwrap()[0];

        let new_ml = format!("{ml_line1}\n{ml_line2}");
        let ops = vec![
            PatchOp::Set { field: "target".into(), value: new_target.clone() },
            PatchOp::Set { field: "ml_target".into(), value: Value::String(new_ml.clone()) },
            PatchOp::Append { field: "flow_target".into(), value: Value::String(append_tag.clone()) },
            PatchOp::Remove { field: "flow_target".into(), value: json!("drop-flow") },
            PatchOp::Append { field: "tags".into(), value: Value::String(append_tag.clone()) },
            PatchOp::Remove { field: "tags".into(), value: json!("drop-tag") },
            PatchOp::Unset { field: "drop_map".into() },
        ];
        let patched = apply_patch_ops(&base, &ops).unwrap();

        let after_fm = &patched.content[patched.parsed.fm_content_start..patched.parsed.fm_content_end];
        let after_yaml2 = &yaml_rust2::YamlLoader::load_from_str(after_fm).unwrap()[0];
        for key in ["id", "title", "type", "untouched_block_list", "untouched_flow_list", "untouched_map"] {
            prop_assert_eq!(patched.parsed.fields.get(key), before.fields.get(key));
            prop_assert_eq!(yaml_rust_lookup(after_yaml2, key), yaml_rust_lookup(before_yaml2, key));
        }

        prop_assert_eq!(patched.parsed.fields.get("target"), Some(&new_target));
        prop_assert_eq!(patched.parsed.fields.get("ml_target"), Some(&Value::String(new_ml)));
        prop_assert!(!patched.parsed.fields.contains_key("drop_map"));
        let flow_after = patched.parsed.fields.get("flow_target").and_then(Value::as_array).unwrap();
        prop_assert!(flow_after.contains(&json!("keep-flow")));
        prop_assert!(flow_after.contains(&Value::String(append_tag.clone())));
        prop_assert!(!flow_after.contains(&json!("drop-flow")));
        let tags = patched.parsed.fields.get("tags").and_then(Value::as_array).unwrap();
        prop_assert!(tags.contains(&Value::String(append_tag)));
        prop_assert!(!tags.contains(&json!("drop-tag")));
        let exp_ca = format!("# {comment_a}\n");
        let exp_cb = format!("# {comment_b}\n");
        prop_assert!(patched.content.contains(&exp_ca));
        prop_assert!(patched.content.contains(&exp_cb));
        prop_assert!(patched.content.ends_with("\n# Nested Oracle\n\nBody stays verbatim.\n"));
    }
}
