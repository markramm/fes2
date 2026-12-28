//! Tests that a batch of patch operations parses the frontmatter and scans the body no more
//! often than it needs to.

use crate::document::thread_parse_counters;
use crate::patcher::apply_patch_ops;
use fes2_model::PatchOp;
use serde_json::json;

const SAMPLE_DOC: &str = concat!(
    "---\n",
    "id: unit-perf\n",
    "title: Unit Perf\n",
    "type: report\n",
    "tags:\n",
    "  - alpha\n",
    "  - beta\n",
    "claims:\n",
    "  - id: c1\n",
    "    assertion: Claim one\n",
    "  - id: c2\n",
    "    assertion: Claim two\n",
    "legacy:\n",
    "  k: 1\n",
    "---\n\n",
    "# Heading One\n\n",
    "Paragraph referencing [[note-a]]. ^b1\n\n",
    "## Section Two\n\n",
    "Second section text.\n\n",
);

#[test]
fn noop_and_body_only_batches_parse_frontmatter_once() {
    let (fm0, body0) = thread_parse_counters();
    let noop = apply_patch_ops(
        SAMPLE_DOC,
        &[PatchOp::Set {
            field: "title".into(),
            value: json!("Unit Perf"),
        }],
    )
    .unwrap();
    let (fm1, body1) = thread_parse_counters();
    assert!(!noop.changed);
    assert_eq!(fm1 - fm0, 1);
    assert_eq!(body1 - body0, 0);

    // Body-only + alternating Set(noop) scans body once and parses frontmatter once (no post-fm reparse).
    let body_patched = apply_patch_ops(
        SAMPLE_DOC,
        &[
            PatchOp::ReplaceBlock {
                block_id: "^b1".into(),
                content: "Updated paragraph.".into(),
            },
            PatchOp::ReplaceBody {
                content: "# Fresh Body\n".into(),
            },
        ],
    )
    .unwrap();
    let (fm2, body2) = thread_parse_counters();
    assert!(body_patched.changed);
    assert_eq!(fm2 - fm1, 1);
    assert_eq!(body2 - body1, 1);
}

#[test]
fn multi_op_frontmatter_batch_runs_constant_two_fm_parses_and_zero_body_scans() {
    let (fm0, body0) = thread_parse_counters();
    let patched = apply_patch_ops(
        SAMPLE_DOC,
        &[
            PatchOp::Set {
                field: "title".into(),
                value: json!("Updated"),
            },
            PatchOp::Set {
                field: "schedule".into(),
                value: json!({"due": "2026-12-31"}),
            },
            PatchOp::Append {
                field: "tags".into(),
                value: json!("gamma"),
            },
            PatchOp::Remove {
                field: "tags".into(),
                value: json!("beta"),
            },
            PatchOp::Append {
                field: "claims".into(),
                value: json!({"id": "c3", "assertion": "Claim three"}),
            },
            PatchOp::Remove {
                field: "claims".into(),
                value: json!("c2"),
            },
            PatchOp::Unset {
                field: "legacy".into(),
            },
        ],
    )
    .unwrap();
    let (fm1, body1) = thread_parse_counters();
    // O(1) constant 2 frontmatter parses (1 pre-batch + 1 post-batch verification oracle) for N=7 ops, 0 body scans.
    assert_eq!(fm1 - fm0, 2);
    assert_eq!(body1 - body0, 0);
    assert!(!patched.parsed.is_body_scanned());

    // Alternating frontmatter edits after an initial body scan reuses cached body scan without rescanning.
    let (fm_alt0, body_alt0) = thread_parse_counters();
    let _alt = apply_patch_ops(
        SAMPLE_DOC,
        &[
            PatchOp::ReplaceSection {
                heading: "Section Two".into(),
                content: "Second section text.".into(), // no-op section content, keeps cached scan
            },
            PatchOp::Set {
                field: "title".into(),
                value: json!("Shifted\nMultiline"),
            },
            PatchOp::ReplaceBlock {
                block_id: "^b1".into(),
                content: "Final block.".into(),
            },
        ],
    )
    .unwrap();
    let (fm_alt1, body_alt1) = thread_parse_counters();
    assert_eq!(fm_alt1 - fm_alt0, 2);
    assert_eq!(body_alt1 - body_alt0, 1);
}
