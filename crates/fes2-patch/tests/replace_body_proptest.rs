#![allow(clippy::unwrap_used)]

use fes2_model::PatchOp;
use fes2_patch::{apply_patch_ops, compute_blake3_hex, compute_layer_hashes, parse_entry};
use proptest::prelude::*;

#[test]
fn replace_body_preserves_frontmatter_comments_quoting_blank_lines_and_crlf() {
    let raw = concat!(
        "\u{feff}---\r\n",
        "# Header comment to preserve byte-for-byte\r\n",
        "id: 'custom-quoted-id'\r\n",
        "\r\n",
        "title: \"Quoted: Title With Colon\" # inline note\r\n",
        "type: note\r\n",
        "tags:\r\n",
        "  - alpha\r\n",
        "  # mid-list comment\r\n",
        "  - 'beta'\r\n",
        "---\r\n",
        "\r\n",
        "# Original Heading\r\n",
        "\r\n",
        "Original body.\r\n",
    );

    let before = parse_entry(raw).unwrap();
    let (fm_hash_before, body_hash_before) = compute_layer_hashes(raw);
    let new_body = concat!(
        "Lead prose above any heading.\n",
        "\n",
        "## Reordered Section Two\n",
        "\n",
        "---\n",
        "\n",
        "# Reordered Section One\n",
        "\n",
        "Anchored claim ^b1\n",
    );

    let patched = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceBody {
            content: new_body.to_owned(),
        }],
    )
    .unwrap();

    assert!(patched.changed);
    assert_eq!(
        &patched.content[..before.body_byte_start],
        &raw[..before.body_byte_start],
        "YAML frontmatter bytes (including BOM, CRLF, comments, blank lines, quoting) must match verbatim"
    );
    assert_eq!(patched.parsed.body_str(), new_body);
    assert_eq!(patched.parsed.fields, before.fields);

    let (fm_hash_after, body_hash_after) = compute_layer_hashes(&patched.content);
    assert_eq!(fm_hash_after, fm_hash_before);
    assert_ne!(body_hash_after, body_hash_before);
    assert_eq!(body_hash_after, compute_blake3_hex(new_body.as_bytes()));
}

#[test]
fn replace_body_is_noop_when_body_matches_verbatim() {
    let raw = "---\nid: noop-1\ntitle: Noop\ntype: note\n---\n\n# Noop\n\nSame body.\n";
    let parsed = parse_entry(raw).unwrap();
    let patched = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceBody {
            content: parsed.body_str().to_owned(),
        }],
    )
    .unwrap();

    assert!(!patched.changed);
    assert_eq!(patched.content, raw);
}

#[test]
fn replace_body_handles_empty_body_and_eof_closing_delimiter() {
    let raw = "---\nid: empty-1\ntitle: Empty\ntype: note\n---\n\nOld text.\n";
    let cleared = apply_patch_ops(
        raw,
        &[PatchOp::ReplaceBody {
            content: String::new(),
        }],
    )
    .unwrap();
    assert!(cleared.changed);
    assert_eq!(cleared.parsed.body_str(), "");
    assert_eq!(
        compute_layer_hashes(&cleared.content).0,
        compute_layer_hashes(raw).0
    );

    // Closing delimiter at EOF with no trailing newline: replacing with non-empty body
    // must insert a newline so the closing `---` stays a valid delimiter line,
    // without swallowing a leading newline in `content` or perturbing `frontmatter_hash`.
    let eof_raw = "---\nid: eof-1\ntitle: EOF\ntype: note\n---";
    let (eof_fm_before, _) = compute_layer_hashes(eof_raw);
    let populated = apply_patch_ops(
        eof_raw,
        &[PatchOp::ReplaceBody {
            content: "Lead line.\n".to_owned(),
        }],
    )
    .unwrap();
    assert!(populated.changed);
    assert_eq!(populated.parsed.body_str(), "Lead line.\n");
    assert_eq!(
        populated.parsed.fields.get("id").and_then(|v| v.as_str()),
        Some("eof-1")
    );
    assert_eq!(
        compute_layer_hashes(&populated.content).0,
        eof_fm_before,
        "adding body to EOF-`---` entry must not change frontmatter_hash"
    );

    // Leading `\n` in body content must be preserved verbatim (not swallowed into `---`).
    let leading_nl_body = "\n# Heading\n\nBody after blank line.\n";
    let with_leading_nl = apply_patch_ops(
        eof_raw,
        &[PatchOp::ReplaceBody {
            content: leading_nl_body.to_owned(),
        }],
    )
    .unwrap();
    assert!(with_leading_nl.changed);
    assert_eq!(with_leading_nl.parsed.body_str(), leading_nl_body);
    assert_eq!(
        compute_layer_hashes(&with_leading_nl.content).0,
        eof_fm_before
    );

    // Same for CRLF EOF-`---` with leading `\r\n` body content.
    let eof_crlf = "---\r\nid: eof-crlf\r\ntitle: EOF CRLF\r\ntype: note\r\n---";
    let (crlf_fm_before, _) = compute_layer_hashes(eof_crlf);
    let crlf_body = "\r\n# CRLF Heading\r\n";
    let crlf_patched = apply_patch_ops(
        eof_crlf,
        &[PatchOp::ReplaceBody {
            content: crlf_body.to_owned(),
        }],
    )
    .unwrap();
    assert_eq!(crlf_patched.parsed.body_str(), crlf_body);
    assert_eq!(
        compute_layer_hashes(&crlf_patched.content).0,
        crlf_fm_before
    );

    // Clearing body back to empty also keeps frontmatter_hash invariant.
    let recleared = apply_patch_ops(
        &with_leading_nl.content,
        &[PatchOp::ReplaceBody {
            content: String::new(),
        }],
    )
    .unwrap();
    assert_eq!(recleared.parsed.body_str(), "");
    assert_eq!(compute_layer_hashes(&recleared.content).0, eof_fm_before);
}

#[test]
fn compute_layer_hashes_handles_plain_markdown_and_bom() {
    let plain = "# Plain Stage-0\n\nNo frontmatter here.\n";
    let (fm_h, body_h) = compute_layer_hashes(plain);
    assert_eq!(fm_h, compute_blake3_hex(b""));
    assert_eq!(body_h, compute_blake3_hex(plain.as_bytes()));

    let bom_plain = "\u{feff}# BOM Plain\n";
    let (bom_fm_h, bom_body_h) = compute_layer_hashes(bom_plain);
    assert_eq!(bom_fm_h, compute_blake3_hex("\u{feff}".as_bytes()));
    assert_eq!(bom_body_h, compute_blake3_hex(b"# BOM Plain\n"));
}

fn arb_frontmatter_prefix() -> impl Strategy<Value = String> {
    (
        prop::bool::ANY,
        prop::bool::ANY,
        "[a-z][a-z0-9-]{1,12}",
        "[A-Za-z0-9 _.-]{1,24}",
        prop::option::of("[A-Za-z0-9 _.-]{1,20}"),
        prop::option::of("[A-Za-z0-9 _.-]{1,20}"),
        prop::bool::ANY,
    )
        .prop_map(
            |(use_crlf, use_bom, id, title, header_comment, inline_comment, blank_line)| {
                let nl = if use_crlf { "\r\n" } else { "\n" };
                let mut out = String::new();
                if use_bom {
                    out.push('\u{feff}');
                }
                out.push_str("---");
                out.push_str(nl);
                if let Some(c) = header_comment {
                    out.push_str("# ");
                    out.push_str(&c);
                    out.push_str(nl);
                }
                out.push_str(&format!("id: '{id}'{nl}"));
                if blank_line {
                    out.push_str(nl);
                }
                if let Some(ic) = inline_comment {
                    out.push_str(&format!("title: \"{title}\"  # {ic}{nl}"));
                } else {
                    out.push_str(&format!("title: \"{title}\"{nl}"));
                }
                out.push_str(&format!("type: note{nl}"));
                out.push_str(&format!("---{nl}"));
                out
            },
        )
}

fn arb_markdown_body() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            Just(String::new()),
            Just("---".to_owned()),
            Just("# Heading One".to_owned()),
            Just("## Sub Heading".to_owned()),
            "[A-Za-z0-9 ,.;:!?\\-\\*_`\\[\\]\\(\\)]{0,40}",
        ],
        0..8,
    )
    .prop_map(|lines| lines.join("\n"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn proptest_replace_body_preserves_frontmatter_bytes_and_fields(
        fm_prefix in arb_frontmatter_prefix(),
        old_body in arb_markdown_body(),
        new_body in arb_markdown_body(),
    ) {
        let raw = format!("{fm_prefix}{old_body}");
        let before = parse_entry(&raw).unwrap();
        let (fm_hash_before, _) = compute_layer_hashes(&raw);

        let patched = apply_patch_ops(
            &raw,
            &[PatchOp::ReplaceBody {
                content: new_body.clone(),
            }],
        )
        .unwrap();

        prop_assert_eq!(patched.changed, new_body != old_body);
        prop_assert_eq!(patched.parsed.frontmatter_raw_str(), fm_prefix.as_str());
        prop_assert_eq!(patched.parsed.body_str(), new_body.as_str());
        prop_assert_eq!(patched.parsed.fields, before.fields);

        let (fm_hash_after, body_hash_after) = compute_layer_hashes(&patched.content);
        prop_assert_eq!(fm_hash_after, fm_hash_before);
        prop_assert_eq!(body_hash_after, compute_blake3_hex(new_body.as_bytes()));

        // Round-trip stability: replacing with current body is a byte-identical no-op.
        let roundtrip = apply_patch_ops(
            &patched.content,
            &[PatchOp::ReplaceBody { content: new_body }],
        )
        .unwrap();
        prop_assert!(!roundtrip.changed);
        prop_assert_eq!(roundtrip.content, patched.content);
    }
}
