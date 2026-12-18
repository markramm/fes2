#![allow(clippy::unwrap_used)]

use fes2_model::{ErrorCode, PatchOp};
use fes2_patch::{
    apply_patch_ops, format_yaml_scalar, parse_entry, verify_untouched_frontmatter_keys,
};
use proptest::prelude::*;
use serde_json::{json, Value};

fn op_set(field: &str, value: Value) -> PatchOp {
    PatchOp::Set {
        field: field.into(),
        value,
    }
}

fn op_append(field: &str, value: Value) -> PatchOp {
    PatchOp::Append {
        field: field.into(),
        value,
    }
}

fn op_remove(field: &str, value: Value) -> PatchOp {
    PatchOp::Remove {
        field: field.into(),
        value,
    }
}

fn extract_fm_slice(raw: &str) -> &str {
    let no_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let after_open = no_bom
        .strip_prefix("---\r\n")
        .or_else(|| no_bom.strip_prefix("---\n"))
        .unwrap();
    after_open
        .split("\r\n---\r\n")
        .next()
        .and_then(|s| s.split("\n---\n").next())
        .unwrap()
}

fn assert_dual_yaml_oracles(raw: &str) -> serde_yaml::Value {
    let fm = extract_fm_slice(raw);
    assert!(
        !fm.contains("{\""),
        "emitted frontmatter must not contain minified JSON object blobs:\n{fm}"
    );
    assert!(
        yaml_rust2::YamlLoader::load_from_str(fm).is_ok(),
        "yaml_rust2 rejected frontmatter:\n{fm}"
    );
    serde_yaml::from_str(fm).unwrap()
}

fn assert_strictly_crlf(raw: &str) {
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
fn block_yaml_emission_for_claims_sources_schedule_verdicts_and_hazards() {
    let base = "---\nid: r-block\ntitle: Block YAML Report\ntype: report\n---\n\n# Report\n";
    let claims = json!([
        {
            "id": "c1",
            "assertion": "Obligated $13M across 14 sites.\nLine two with --- marker.",
            "verdict": "yes",
            "ratio": "12:30",
            "code": "0005",
            "reviewed_on": "2026-01-01",
            "tags": ["finance", "on", "null"],
            "evidence": {"merge_hazard": "<<", "tilde": "~", "empty_map": {}, "empty_arr": []}
        }
    ]);
    let sources = json!([
        {"url": "https://example.gov/filing/1", "title": "Primary Filing", "verified": true, "short_date": "2026-1-5"},
        {"title": "Archival Ledger", "notes": "off"}
    ]);
    let schedule = json!({
        "cadence": "weekly",
        "due_time": "190:20:30.15",
        "equals_lit": "=",
        "doc_end": "...",
        "window": {"start": "2026-04-01", "end": "2026-06-30"},
        "milestones": ["m1", "no"],
        "placeholders": {},
        "gates": []
    });
    let verdicts = json!([{"reviewer": "agent:audit", "outcome": "supported", "confidence": 0.95}]);

    let ops = [
        op_set("claims", claims.clone()),
        op_set("sources", sources.clone()),
        op_set("schedule", schedule.clone()),
        op_set("verdicts", verdicts.clone()),
        op_set("empty_obj", json!({})),
        op_set("empty_list", json!([])),
    ];
    let patched = apply_patch_ops(base, &ops).unwrap();

    let _oracle = assert_dual_yaml_oracles(&patched.content);
    assert!(patched.content.contains(concat!(
        "claims:\n",
        "  - assertion: \"Obligated $13M across 14 sites.\\nLine two with --- marker.\"\n",
        "    code: \"0005\"\n",
        "    evidence:\n",
        "      empty_arr: []\n",
        "      empty_map: {}\n",
        "      merge_hazard: \"<<\"\n",
        "      tilde: \"~\"\n",
        "    id: c1\n",
        "    ratio: \"12:30\"\n",
        "    reviewed_on: \"2026-01-01\"\n",
        "    tags:\n",
        "      - finance\n",
        "      - \"on\"\n",
        "      - \"null\"\n",
        "    verdict: \"yes\"\n",
    )));
    assert!(patched.content.contains("empty_obj: {}\n"));
    assert!(patched.content.contains("empty_list: []\n"));
    assert_eq!(patched.parsed.fields.get("claims"), Some(&claims));
    assert_eq!(patched.parsed.fields.get("sources"), Some(&sources));
    assert_eq!(patched.parsed.fields.get("schedule"), Some(&schedule));
    assert_eq!(patched.parsed.fields.get("verdicts"), Some(&verdicts));
}

#[test]
fn block_yaml_emission_handles_nested_arrays_first_key_collections_crlf_and_bom() {
    let base = "\u{feff}---\r\nid: crlf-nested\r\ntitle: CRLF Nested\r\ntype: note\r\n---\r\n\r\n# Body\r\n";
    // First lexicographical key in list-item object is itself a non-empty Array (`a_list`) or Object (`a_map`).
    let complex_list = json!([
        {
            "a_list": [{"k": "yes"}, {"k": "0123"}],
            "z_id": "item-1"
        },
        {
            "a_map": {"inner:key": "12:00", "flag": false},
            "z_id": "item-2"
        },
        {},
    ]);
    let matrix = json!([["r1c1", "no"], [], [{"cell": "2026-12-18"}]]);

    let patched = apply_patch_ops(
        base,
        &[
            op_set("complex", complex_list.clone()),
            op_set("matrix", matrix.clone()),
        ],
    )
    .unwrap();

    assert!(patched.content.starts_with('\u{feff}'));
    assert_strictly_crlf(&patched.content);
    let _oracle = assert_dual_yaml_oracles(&patched.content);
    let reparsed = parse_entry(&patched.content).unwrap();
    assert_eq!(reparsed.fields.get("complex"), Some(&complex_list));
    assert_eq!(reparsed.fields.get("matrix"), Some(&matrix));
}

const SURGICAL_OBJ_RAW: &str = concat!(
    "---\n",
    "# Top header comment\n",
    "id: surgical-obj\n",
    "title: Surgical Object Lists\n",
    "type: report\n",
    "claims: # header comment on claims\n",
    "  # leading claims divider: keep me\n",
    "  - id: 'c1' # inline c1 id note\n",
    "    assertion: 'Revenue grew 18%' # verified 10-K\n",
    "    note: |\n",
    "      Literal block scalar line 1\n",
    "      # hash inside c1 block scalar\n",
    "  # mid-list divider before c2\n",
    "  - id: c2\n",
    "    # indented internal c2 comment to excise with c2\n",
    "    assertion: Draft obsolete estimate\n",
    "sources:\n",
    "    - url: https://example.gov/keep\n",
    "      title: Keep Filing # keep filing comment\n",
    "    - url: https://example.gov/drop\n",
    "      title: Drop URL Filing\n",
    "    - title: Archival Ledger 1998\n",
    "      publisher: County Clerk\n",
    "verdicts:\n",
    "- reviewer: alice # keep alice comment\n",
    "  decision: pass\n",
    "- reviewer: bob\n",
    "  decision: hold\n",
    "# trailing comment before status\n",
    "status: draft\n",
    "---\n\n",
    "# Body\n",
);

#[test]
fn surgical_append_preserves_object_indentation_siblings_and_comments() {
    let appended = apply_patch_ops(
        SURGICAL_OBJ_RAW,
        &[
            op_append(
                "claims",
                json!({"id": "c3", "assertion": "Margin held at 22%", "verified": "yes"}),
            ),
            op_append(
                "sources",
                json!({"url": "https://example.gov/new", "title": "New Source"}),
            ),
            op_append("verdicts", json!({"reviewer": "carol", "decision": "pass"})),
        ],
    )
    .unwrap();

    let _ = assert_dual_yaml_oracles(&appended.content);
    assert!(appended.content.contains(concat!(
        "claims: # header comment on claims\n",
        "  # leading claims divider: keep me\n",
        "  - id: 'c1' # inline c1 id note\n",
        "    assertion: 'Revenue grew 18%' # verified 10-K\n",
        "    note: |\n",
        "      Literal block scalar line 1\n",
        "      # hash inside c1 block scalar\n",
    )));
    assert!(appended.content.contains(concat!(
        "  - assertion: \"Margin held at 22%\"\n",
        "    id: c3\n",
        "    verified: \"yes\"\n",
    )));
    assert!(appended.content.contains(concat!(
        "    - title: New Source\n",
        "      url: \"https://example.gov/new\"\n",
    )));
    assert!(appended.content.contains(concat!(
        "- decision: pass\n",
        "  reviewer: carol\n",
        "# trailing comment before status\n",
    )));
}

#[test]
fn surgical_remove_by_key_and_value_preserves_sibling_objects_and_comments() {
    let appended = apply_patch_ops(
        SURGICAL_OBJ_RAW,
        &[op_append(
            "claims",
            json!({"id": "c3", "assertion": "Margin held at 22%", "verified": "yes"}),
        )],
    )
    .unwrap();

    let removed = apply_patch_ops(
        &appended.content,
        &[
            op_remove("claims", json!("c2")),
            op_remove("sources", json!("https://example.gov/drop")),
            op_remove("sources", json!("Archival Ledger 1998")),
            op_remove("verdicts", json!({"reviewer": "bob", "decision": "hold"})),
        ],
    )
    .unwrap();

    let _ = assert_dual_yaml_oracles(&removed.content);
    assert!(!removed.content.contains("Draft obsolete estimate"));
    assert!(!removed
        .content
        .contains("indented internal c2 comment to excise"));
    assert!(!removed.content.contains("https://example.gov/drop"));
    assert!(!removed.content.contains("Archival Ledger 1998"));
    assert!(!removed.content.contains("reviewer: bob"));
    assert!(removed.content.contains(concat!(
        "claims: # header comment on claims\n",
        "  # leading claims divider: keep me\n",
        "  - id: 'c1' # inline c1 id note\n",
        "    assertion: 'Revenue grew 18%' # verified 10-K\n",
        "    note: |\n",
        "      Literal block scalar line 1\n",
        "      # hash inside c1 block scalar\n",
        "  # mid-list divider before c2\n",
        "  - assertion: \"Margin held at 22%\"\n",
        "    id: c3\n",
        "    verified: \"yes\"\n",
    )));
    assert!(removed
        .content
        .contains("      title: Keep Filing # keep filing comment\n"));
    assert!(removed
        .content
        .contains("- reviewer: alice # keep alice comment\n"));
    assert!(removed
        .content
        .contains("# trailing comment before status\nstatus: draft\n"));

    let before_parsed = parse_entry(SURGICAL_OBJ_RAW).unwrap();
    let after_parsed = parse_entry(&removed.content).unwrap();
    let touched_ops = [
        op_remove("claims", json!("c2")),
        op_remove("sources", json!("https://example.gov/drop")),
        op_remove("verdicts", json!({})),
    ];
    verify_untouched_frontmatter_keys(&before_parsed.fields, &after_parsed.fields, &touched_ops)
        .unwrap();
    assert_eq!(after_parsed.fields["claims"].as_array().unwrap().len(), 2);
    assert_eq!(after_parsed.fields["sources"].as_array().unwrap().len(), 1);
    assert_eq!(after_parsed.fields["verdicts"].as_array().unwrap().len(), 1);
}

const SINGLE_PASS_RAW: &str = concat!(
    "---\n",
    "id: single-pass-1\n",
    "title: Single Pass Batch\n",
    "type: report\n",
    "keep_scalar: untouched\n",
    "tags:\n",
    "  - initial\n",
    "  - drop-me\n",
    "claims:\n",
    "  - id: c1\n",
    "    assertion: Keep claim one\n",
    "  - id: c2\n",
    "    assertion: Drop claim two\n",
    "legacy_blob:\n",
    "  old: 1\n",
    "---\n\n",
    "# Main Report\n\n",
    "Intro referencing [[target-note]]. ^blk-intro\n\n",
    "## Findings\n\n",
    "Original finding. ^dup-check\n\n",
    "```markdown\n",
    "## Ignored Fenced Heading\n",
    "```\n",
);

#[test]
fn single_pass_frontmatter_batch_defers_body_scan_and_matches_full_parse() {
    let batch_ops = [
        op_set("title", json!("Updated Single Pass")),
        op_set("schedule", json!({"owner": "alice", "due": "2026-12-31"})),
        op_append("tags", json!("wave-d")),
        op_remove("tags", json!("drop-me")),
        op_append(
            "claims",
            json!({"id": "c3", "assertion": "Added claim three"}),
        ),
        op_remove("claims", json!("c2")),
        PatchOp::Unset {
            field: "legacy_blob".into(),
        },
    ];
    let patched = apply_patch_ops(SINGLE_PASS_RAW, &batch_ops).unwrap();
    assert!(!patched.parsed.is_body_scanned());

    assert_eq!(patched.parsed.fields["keep_scalar"], json!("untouched"));
    assert_eq!(patched.parsed.fields["schedule"]["owner"], json!("alice"));
    assert!(patched.parsed.body_str().contains("## Findings"));
    assert!(patched
        .parsed
        .frontmatter_raw_str()
        .contains("schedule:\n  due: \"2026-12-31\"\n  owner: alice\n"));
    assert!(!patched.parsed.is_body_scanned());

    // Dereferencing body spans scans the Markdown body lazily on demand and matches full parse_entry.
    assert_eq!(patched.parsed.headings.len(), 2);
    assert_eq!(patched.parsed.wikilinks.len(), 1);
    assert_eq!(patched.parsed.blocks.len(), 2);
    assert!(patched.parsed.is_body_scanned());

    let full = parse_entry(&patched.content).unwrap();
    assert_eq!(patched.parsed.fields, full.fields);
    assert_eq!(patched.parsed.key_spans, full.key_spans);
    assert_eq!(patched.parsed.headings, full.headings);
    assert_eq!(patched.parsed.blocks, full.blocks);
    assert_eq!(patched.parsed.body_lines, full.body_lines);
}

#[test]
fn single_pass_mixed_batch_tracks_shifted_block_lines_and_matches_full_parse() {
    let mixed_ops = [
        op_append("claims", json!({"id": "c4", "assertion": "Fourth claim"})),
        PatchOp::ReplaceSection {
            heading: "Findings".into(),
            content: "Updated finding line. ^dup-check".into(),
        },
        PatchOp::AppendSection {
            heading: "Findings".into(),
            content: "Appended finding note.".into(),
        },
        PatchOp::ReplaceBlock {
            block_id: "^blk-intro".into(),
            content: "Refreshed intro with [[target-note]].".into(),
        },
    ];
    let mixed = apply_patch_ops(SINGLE_PASS_RAW, &mixed_ops).unwrap();

    let eager = parse_entry(&mixed.content).unwrap();
    assert_eq!(mixed.parsed.fields, eager.fields);
    assert_eq!(mixed.parsed.key_spans, eager.key_spans);
    assert_eq!(mixed.parsed.headings, eager.headings);
    assert_eq!(mixed.parsed.blocks, eager.blocks);

    let with_dup_blk = format!("{}\nDuplicate tail. ^dup-check\n", mixed.content);
    let set_extra = op_set("extra_obj", json!({"k1": "v1", "k2": "v2", "k3": "v3"}));
    let err = apply_patch_ops(
        &with_dup_blk,
        &[
            set_extra.clone(),
            PatchOp::ReplaceBlock {
                block_id: "dup-check".into(),
                content: "Fail".into(),
            },
        ],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    let after_set = apply_patch_ops(&with_dup_blk, &[set_extra]).unwrap();
    let expected_eager_err = parse_entry(&after_set.content)
        .unwrap()
        .find_unique_block("dup-check")
        .unwrap_err();
    assert_eq!(err.message, expected_eager_err.message);
}

#[test]
fn regression_keep_chomp_append_overlong_yaml_key_and_flow_to_block_comment() {
    // 1. Keep-chomp (`|+` and `>+`) last list item with trailing blank lines preserves newlines on Append.
    let keep_chomp = "---\nid: kc-1\ntitle: Keep Chomp\ntype: note\nitems:\n  - |+\n    text\n\n\nz: 1\n---\nBody.\n";
    let kc_patched = apply_patch_ops(keep_chomp, &[op_append("items", json!("b"))]).unwrap();
    let kc_eager = parse_entry(&kc_patched.content).unwrap();
    assert_eq!(kc_patched.parsed.fields, kc_eager.fields);
    assert_eq!(kc_eager.fields["items"], json!(["text\n\n\n", "b"]));
    assert_eq!(kc_eager.fields["z"], json!(1));

    // 2. Implicit YAML mapping key > 1024 chars is rejected fail-closed by the post-patch oracle.
    let base = "---\nid: k-long\ntitle: Long Key\ntype: note\n---\nBody.\n";
    let long_key = "k".repeat(1100);
    let mut overlong_map = serde_json::Map::new();
    overlong_map.insert(long_key, json!(1));
    let err = apply_patch_ops(base, &[op_set("obj", Value::Object(overlong_map))]).unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);

    // 3. Trailing inline comment on a flow list/object survives conversion to multi-line block YAML.
    let flow_comment =
        "---\nid: fc-1\ntitle: Flow Comment\ntype: note\ntags: [a, b] # keep tags note\nmeta: {x: 1} # keep meta note\n---\nBody.\n";
    let fc_patched = apply_patch_ops(
        flow_comment,
        &[
            op_append("tags", json!("c")),
            op_set("meta", json!({"x": 1, "y": 2})),
        ],
    )
    .unwrap();
    assert!(fc_patched
        .content
        .contains("tags: # keep tags note\n  - a\n  - b\n  - c\n"));
    assert!(fc_patched
        .content
        .contains("meta: # keep meta note\n  x: 1\n  \"y\": 2\n"));
    let fc_eager = parse_entry(&fc_patched.content).unwrap();
    assert_eq!(fc_patched.parsed.fields, fc_eager.fields);
    assert_eq!(fc_patched.parsed.key_spans, fc_eager.key_spans);
}

fn arb_hazard_scalar() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("yes".to_owned()),
        Just("no".to_owned()),
        Just("on".to_owned()),
        Just("off".to_owned()),
        Just("null".to_owned()),
        Just("~".to_owned()),
        Just("12:30".to_owned()),
        Just("0007".to_owned()),
        Just("2026-12-18".to_owned()),
        Just("<<".to_owned()),
        Just("line1\nline2".to_owned()),
        "[a-zA-Z][a-zA-Z0-9 _/-]{1,18}",
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn proptest_structured_list_and_object_batches_preserve_siblings_and_roundtrip_yaml12(
        c1_text in arb_hazard_scalar(),
        c2_text in arb_hazard_scalar(),
        c3_text in arb_hazard_scalar(),
        sched_val in arb_hazard_scalar(),
        comment_keep in "[a-zA-Z0-9 _-]{3,18}",
        use_crlf in any::<bool>(),
        indent_spaces in prop_oneof![Just(0usize), Just(2usize), Just(4usize)],
        remove_by_key in any::<bool>(),
    ) {
        let nl = if use_crlf { "\r\n" } else { "\n" };
        let ind = " ".repeat(indent_spaces);
        let cind = format!("{ind}  ");
        let raw = format!(
            concat!(
                "---{nl}",
                "id: prop-wd{nl}",
                "title: Prop Wave D{nl}",
                "type: report{nl}",
                "untouched_note: {keep_sc}{nl}",
                "claims:{nl}",
                "{ind}- id: c1 # {comm}{nl}",
                "{cind}assertion: {c1}{nl}",
                "{ind}- id: c2{nl}",
                "{cind}assertion: {c2}{nl}",
                "---{nl}{nl}",
                "# Body{nl}{nl}",
                "Untouched prose with [[link-1]]. ^b1{nl}",
            ),
            nl = nl,
            ind = ind,
            cind = cind,
            keep_sc = format_yaml_scalar(&sched_val),
            comm = comment_keep,
            c1 = format_yaml_scalar(&c1_text),
            c2 = format_yaml_scalar(&c2_text),
        );

        let remove_val = if remove_by_key {
            json!("c2")
        } else {
            json!({"id": "c2", "assertion": c2_text})
        };
        let new_schedule = json!({
            "window": {"due": "2026-12-31", "ratio": "12:30"},
            "note": sched_val,
            "flags": ["yes", "0005"]
        });

        let patched = apply_patch_ops(
            &raw,
            &[
                op_append("claims", json!({"id": "c3", "assertion": c3_text})),
                op_remove("claims", remove_val),
                op_set("schedule", new_schedule.clone()),
            ],
        )
        .unwrap();

        prop_assert!(!patched.parsed.is_body_scanned());
        if use_crlf {
            assert_strictly_crlf(&patched.content);
        }

        let _ = assert_dual_yaml_oracles(&patched.content);
        let expected_c1_block = format!(
            "{ind}- id: c1 # {comment_keep}{nl}{cind}assertion: {}{nl}",
            format_yaml_scalar(&c1_text)
        );
        prop_assert!(
            patched.content.contains(&expected_c1_block),
            "sibling c1 and inline comment must survive byte-for-byte:\n{}",
            patched.content
        );

        let eager = parse_entry(&patched.content).unwrap();
        prop_assert_eq!(&patched.parsed.fields, &eager.fields);
        prop_assert_eq!(&patched.parsed.key_spans, &eager.key_spans);
        prop_assert_eq!(patched.parsed.fm_content_start, eager.fm_content_start);
        prop_assert_eq!(patched.parsed.fm_content_end, eager.fm_content_end);
        prop_assert_eq!(patched.parsed.body_byte_start, eager.body_byte_start);
        prop_assert_eq!(patched.parsed.frontmatter_lines, eager.frontmatter_lines);
        prop_assert_eq!(&patched.parsed.headings, &eager.headings);
        prop_assert_eq!(&patched.parsed.blocks, &eager.blocks);
        prop_assert_eq!(patched.parsed.body_lines, eager.body_lines);
        prop_assert_eq!(&patched.parsed.wikilinks, &eager.wikilinks);
        prop_assert_eq!(patched.parsed.fields.get("schedule"), Some(&new_schedule));
        let claims_arr = patched.parsed.fields["claims"].as_array().unwrap();
        prop_assert_eq!(claims_arr.len(), 2);
        prop_assert_eq!(&claims_arr[0], &json!({"id": "c1", "assertion": c1_text}));
        prop_assert_eq!(&claims_arr[1], &json!({"id": "c3", "assertion": c3_text}));
    }
}
