#![allow(clippy::unwrap_used)]

use fes2_model::PatchOp;
use fes2_patch::apply_patch_ops;

#[test]
fn append_section_inserts_above_trailing_hr_before_next_heading() {
    let raw = concat!(
        "---\n",
        "id: d-1\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Open items\n\n",
        "- First item\n",
        "- Second item\n\n",
        "---\n\n",
        "## Work Log\n\n",
        "- 2026-12-17: Initial pass\n",
    );

    let patched = apply_patch_ops(
        raw,
        &[PatchOp::AppendSection {
            heading: "Open items".to_owned(),
            content: "- Third item".to_owned(),
        }],
    )
    .unwrap();

    assert!(patched.changed);
    let expected = concat!(
        "---\n",
        "id: d-1\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Open items\n\n",
        "- First item\n",
        "- Second item\n",
        "- Third item\n\n",
        "---\n\n",
        "## Work Log\n\n",
        "- 2026-12-17: Initial pass\n",
    );
    assert_eq!(patched.content, expected);
}

#[test]
fn append_section_inserts_above_trailing_hr_at_eof_for_all_hr_markers() {
    for marker in ["---", "***", "___"] {
        let raw = format!(
            "---\nid: d-2\ntitle: Draft\ntype: draft\n---\n\n## Notes\n\n- One\n\n{marker}\n"
        );
        let patched = apply_patch_ops(
            &raw,
            &[PatchOp::AppendSection {
                heading: "Notes".to_owned(),
                content: "- Two".to_owned(),
            }],
        )
        .unwrap();
        let expected = format!(
            "---\nid: d-2\ntitle: Draft\ntype: draft\n---\n\n## Notes\n\n- One\n- Two\n\n{marker}\n"
        );
        assert_eq!(patched.content, expected, "marker={marker}");
    }
}

#[test]
fn append_section_without_trailing_hr_appends_at_section_end() {
    let raw = concat!(
        "---\n",
        "id: d-3\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Notes\n\n",
        "Part one.\n\n",
        "---\n\n",
        "Part two.\n\n",
        "## Next\n\n",
        "Following.\n",
    );
    let patched = apply_patch_ops(
        raw,
        &[PatchOp::AppendSection {
            heading: "Notes".to_owned(),
            content: "Part three.".to_owned(),
        }],
    )
    .unwrap();
    let expected = concat!(
        "---\n",
        "id: d-3\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Notes\n\n",
        "Part one.\n\n",
        "---\n\n",
        "Part two.\n",
        "Part three.\n\n",
        "## Next\n\n",
        "Following.\n",
    );
    assert_eq!(patched.content, expected);
}

#[test]
fn append_section_does_not_confuse_hr_inside_fenced_code_block_or_setext_heading() {
    let raw_fence = concat!(
        "---\n",
        "id: d-4\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Snippet\n\n",
        "```yaml\n",
        "---\n",
        "key: val\n",
        "---\n",
        "```\n\n",
        "## Next\n\n",
        "Tail.\n",
    );
    let patched_fence = apply_patch_ops(
        raw_fence,
        &[PatchOp::AppendSection {
            heading: "Snippet".to_owned(),
            content: "After fence.".to_owned(),
        }],
    )
    .unwrap();
    assert!(
        patched_fence
            .content
            .contains("```\nAfter fence.\n\n## Next"),
        "must append after closing code fence:\n{}",
        patched_fence.content
    );

    let raw_setext = concat!(
        "---\n",
        "id: d-5\n",
        "title: Draft\n",
        "type: draft\n",
        "---\n\n",
        "## Notes\n\n",
        "Subheading\n",
        "---\n\n",
        "## Next\n",
    );
    let patched_setext = apply_patch_ops(
        raw_setext,
        &[PatchOp::AppendSection {
            heading: "Notes".to_owned(),
            content: "Under setext.".to_owned(),
        }],
    )
    .unwrap();
    assert!(
        patched_setext
            .content
            .contains("Subheading\n---\nUnder setext.\n\n## Next"),
        "must not split setext heading underline:\n{}",
        patched_setext.content
    );
}

#[test]
fn append_section_into_empty_hr_only_section_and_crlf_preservation() {
    let raw = "---\r\nid: d-6\r\ntitle: Draft\r\ntype: draft\r\n---\r\n\r\n## Open\r\n\r\n---\r\n\r\n## Log\r\n";
    let patched = apply_patch_ops(
        raw,
        &[PatchOp::AppendSection {
            heading: "Open".to_owned(),
            content: "- Added item".to_owned(),
        }],
    )
    .unwrap();
    assert_eq!(
        patched.content,
        "---\r\nid: d-6\r\ntitle: Draft\r\ntype: draft\r\n---\r\n\r\n## Open\r\n\r\n- Added item\r\n\r\n---\r\n\r\n## Log\r\n"
    );
}
