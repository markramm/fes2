#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, Outcome, PatchOp, PatchRequest, Request, SectionRequest,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const TEST_KB_YAML: &str = r#"
version: 2
name: legacy-test
types:
  ticket:
    default_path: "tickets/{id}.md"
    fields:
      status:
        type: select
        options: [draft, ready, done]
        default: draft
      priority:
        type: select
        options: [low, medium, high]
        default: medium
      owner:
        type: text
        required: true
      refs:
        type: ref_list
      notes_meta:
        type: object
        properties:
          reviewer: { type: text, required: true }
    state_machine:
      field: status
      initial: draft
      states: [draft, ready, done]
      transitions:
        - { from: draft, to: [ready] }
        - { from: ready, to: [done] }
      state_requirements:
        ready:
          - path: notes_meta.reviewer
            non_empty: true
  note:
    default_path: "notes/{id}.md"
    fields: {}
"#;

fn init_engine() -> Result<(TempDir, std::path::PathBuf, Engine), Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("legacy-test");
    std::fs::create_dir_all(kb_dir.join("tickets"))?;
    std::fs::create_dir_all(kb_dir.join("notes"))?;
    std::fs::write(kb_dir.join("kb.yaml"), TEST_KB_YAML)?;
    let cache_dir = tmp.path().join("cache");
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    Ok((tmp, kb_dir, engine))
}

fn patch(engine: &Engine, id: &str, ops: Vec<PatchOp>) -> Result<Outcome, fes2_model::FesError> {
    engine.execute(Request::Patch(PatchRequest {
        kb: None,
        id: id.into(),
        expect_hash: None,
        reason: None,
        ops,
        ..Default::default()
    }))
}

#[test]
fn patch_allows_unrelated_edits_on_legacy_entry_with_undeclared_fields_and_legacy_values(
) -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;
    // Legacy entry on disk has:
    // - pre-existing undeclared frontmatter fields (`legacy_v1_author`, `legacy_notes`)
    // - pre-existing legacy enum value on `priority: p0-legacy`
    // - missing newly-required field `owner`
    let legacy_raw = concat!(
        "---\n",
        "id: t-legacy\n",
        "title: Legacy Ticket\n",
        "type: ticket\n",
        "status: draft\n",
        "priority: p0-legacy\n",
        "legacy_v1_author: alice\n",
        "legacy_notes:\n",
        "  - migrated from v1\n",
        "tags:\n",
        "  - imported\n",
        "---\n\n",
        "# Legacy Ticket\n\n",
        "Line one of legacy prose\n",
        "Line two of legacy prose. ^blk-legacy\n",
    );
    let ticket_path = kb_dir.join("tickets/t-legacy.md");
    std::fs::write(&ticket_path, legacy_raw)?;

    // 1. Appending a tag succeeds and preserves untouched legacy fields byte-for-byte.
    patch(
        &engine,
        "t-legacy",
        vec![PatchOp::Append {
            field: "tags".into(),
            value: json!("triaged"),
        }],
    )?;
    let after_tag = std::fs::read_to_string(&ticket_path)?;
    assert!(after_tag.contains("legacy_v1_author: alice\n"));
    assert!(after_tag.contains("priority: p0-legacy\n"));
    assert!(after_tag.contains("  - imported\n  - triaged\n"));

    // 2. Replacing a multi-line body block succeeds even with legacy frontmatter.
    patch(
        &engine,
        "t-legacy",
        vec![PatchOp::ReplaceBlock {
            block_id: "blk-legacy".into(),
            content: "Updated paragraph line A\nUpdated paragraph line B".into(),
        }],
    )?;
    let Outcome::Section(sec) = engine.execute(Request::Section(SectionRequest {
        kb: None,
        id: "t-legacy".into(),
        heading: None,
        block: Some("^blk-legacy".into()),
    }))?
    else {
        return Err("expected Section outcome".into());
    };
    assert_eq!(sec.end_line - sec.start_line, 1);
    assert!(sec
        .content
        .contains("Updated paragraph line A\nUpdated paragraph line B ^blk-legacy"));

    // 3. Valid status transition + satisfying state requirement succeeds without touching `owner`/`priority`/`legacy_v1_author`.
    patch(
        &engine,
        "t-legacy",
        vec![
            PatchOp::Set {
                field: "notes_meta".into(),
                value: json!({"reviewer": "bob"}),
            },
            PatchOp::Set {
                field: "status".into(),
                value: json!("ready"),
            },
        ],
    )?;

    // 4. Unsetting a legacy undeclared field succeeds (allows cleanup).
    patch(
        &engine,
        "t-legacy",
        vec![PatchOp::Unset {
            field: "legacy_v1_author".into(),
        }],
    )?;
    let after_unset = std::fs::read_to_string(&ticket_path)?;
    assert!(!after_unset.contains("legacy_v1_author"));
    Ok(())
}

#[test]
fn patch_still_rejects_caller_introduced_violations_and_invalid_transitions() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;
    let legacy_raw = concat!(
        "---\n",
        "id: t-strict\n",
        "title: Strict Check Ticket\n",
        "type: ticket\n",
        "status: draft\n",
        "legacy_extra: keep-me\n",
        "---\n\n",
        "# Strict Check Ticket\n",
    );
    std::fs::write(kb_dir.join("tickets/t-strict.md"), legacy_raw)?;

    // Caller introducing an undeclared field is strictly rejected.
    let err_undec = patch(
        &engine,
        "t-strict",
        vec![PatchOp::Set {
            field: "rogue_field".into(),
            value: json!("nope"),
        }],
    )
    .unwrap_err();
    assert_eq!(err_undec.code, ErrorCode::ValidationFailed);

    // Caller setting an invalid select option on a declared field is rejected.
    let err_sel = patch(
        &engine,
        "t-strict",
        vec![PatchOp::Set {
            field: "priority".into(),
            value: json!("urgent-invalid"),
        }],
    )
    .unwrap_err();
    assert_eq!(err_sel.code, ErrorCode::ValidationFailed);

    // Caller transitioning status without meeting state_requirements is rejected.
    let err_req = patch(
        &engine,
        "t-strict",
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("ready"),
        }],
    )
    .unwrap_err();
    assert_eq!(err_req.code, ErrorCode::ValidationFailed);
    assert_eq!(err_req.violations()[0].field, "notes_meta.reviewer");

    // Caller attempting a forbidden state transition is rejected with TransitionDenied.
    let err_trans = patch(
        &engine,
        "t-strict",
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("done"),
        }],
    )
    .unwrap_err();
    assert_eq!(err_trans.code, ErrorCode::TransitionDenied);

    // Caller clearing a universal required field (`title`) is rejected.
    let err_title = patch(
        &engine,
        "t-strict",
        vec![PatchOp::Set {
            field: "title".into(),
            value: json!("   "),
        }],
    )
    .unwrap_err();
    assert_eq!(err_title.code, ErrorCode::ValidationFailed);

    // `create` still enforces strict whole-entry validation (rejects undeclared + missing required).
    let mut bad_fields = BTreeMap::new();
    bad_fields.insert("legacy_extra".into(), json!("nope"));
    let create_err = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "ticket".into(),
            id: Some("t-new-bad".into()),
            title: "Bad New".into(),
            summary: None,
            tags: vec![],
            fields: bad_fields,
            body: "Body".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(create_err.code, ErrorCode::ValidationFailed);
    Ok(())
}

#[test]
fn patch_handles_legacy_undeclared_entry_type_and_state_requirement_invariants() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    // 1. Entry with legacy undeclared `type: v1_memo` can be tagged, but changing `type` to another unknown type fails.
    std::fs::write(
        kb_dir.join("notes/legacy-type.md"),
        "---\nid: legacy-type\ntitle: Old Memo\ntype: v1_memo\n---\n\nBody text.\n",
    )?;
    patch(
        &engine,
        "legacy-type",
        vec![PatchOp::Append {
            field: "tags".into(),
            value: json!("archived"),
        }],
    )?;
    let bad_type = patch(
        &engine,
        "legacy-type",
        vec![PatchOp::Set {
            field: "type".into(),
            value: json!("nonexistent_type"),
        }],
    )
    .unwrap_err();
    assert_eq!(bad_type.code, ErrorCode::ValidationFailed);
    patch(
        &engine,
        "legacy-type",
        vec![PatchOp::Set {
            field: "type".into(),
            value: json!("note"),
        }],
    )?;

    // 2. Legacy ticket already in `status: ready` missing `notes_meta.reviewer`:
    //    - touching unrelated `tags` succeeds,
    //    - touching `notes_meta` with invalid value fails!
    std::fs::write(
        kb_dir.join("tickets/t-already-ready.md"),
        "---\nid: t-already-ready\ntitle: Already Ready\ntype: ticket\nstatus: ready\n---\n\nBody.\n",
    )?;
    patch(
        &engine,
        "t-already-ready",
        vec![PatchOp::Append {
            field: "tags".into(),
            value: json!("keep-moving"),
        }],
    )?;
    let break_req = patch(
        &engine,
        "t-already-ready",
        vec![PatchOp::Set {
            field: "notes_meta".into(),
            value: json!({}),
        }],
    )
    .unwrap_err();
    assert_eq!(break_req.code, ErrorCode::ValidationFailed);
    Ok(())
}

#[test]
fn patch_stage3_retyping_coercion_and_universal_field_validation() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    // 1. Legacy undeclared type still coerces universal `tags` scalar and validates touched universal fields.
    std::fs::write(
        kb_dir.join("notes/s3-legacy-memo.md"),
        "---\nid: s3-legacy-memo\ntitle: Legacy Memo\ntype: v1_memo\nlegacy_keep: true\n---\n\nBody.\n",
    )?;
    patch(
        &engine,
        "s3-legacy-memo",
        vec![PatchOp::Set {
            field: "tags".into(),
            value: json!("solo-tag"),
        }],
    )?;
    let raw_after = std::fs::read_to_string(kb_dir.join("notes/s3-legacy-memo.md"))?;
    assert!(raw_after.contains("tags:\n  - solo-tag\n"));

    let bad_summary = patch(
        &engine,
        "s3-legacy-memo",
        vec![PatchOp::Set {
            field: "summary".into(),
            value: json!(12345),
        }],
    )
    .unwrap_err();
    assert_eq!(bad_summary.code, ErrorCode::ValidationFailed);

    let bad_tags = patch(
        &engine,
        "s3-legacy-memo",
        vec![PatchOp::Set {
            field: "tags".into(),
            value: json!([123]),
        }],
    )
    .unwrap_err();
    assert_eq!(bad_tags.code, ErrorCode::ValidationFailed);

    // 2. Re-typing into a declared `ticket` enforces `owner: required` + coerces `refs` under target type
    //    while keeping untouched pre-existing `legacy_keep` permissive.
    let missing_owner = patch(
        &engine,
        "s3-legacy-memo",
        vec![PatchOp::Set {
            field: "type".into(),
            value: json!("ticket"),
        }],
    )
    .unwrap_err();
    assert_eq!(missing_owner.code, ErrorCode::ValidationFailed);
    assert_eq!(missing_owner.violations()[0].field, "owner");

    patch(
        &engine,
        "s3-legacy-memo",
        vec![
            PatchOp::Set {
                field: "type".into(),
                value: json!("ticket"),
            },
            PatchOp::Set {
                field: "owner".into(),
                value: json!("alice"),
            },
            PatchOp::Set {
                field: "refs".into(),
                value: json!("other-note"),
            },
        ],
    )?;
    let retyped_raw = std::fs::read_to_string(kb_dir.join("notes/s3-legacy-memo.md"))?;
    assert!(retyped_raw.contains("refs:\n  - other-note\n"));
    assert!(retyped_raw.contains("legacy_keep: true\n"));
    Ok(())
}

#[test]
fn patch_stage3_unset_state_guard_legacy_state_escape_and_dup_block() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    // 3. Unsetting or nulling a `state_machine` field while entry holds a state is rejected.
    std::fs::write(
        kb_dir.join("tickets/t-state-guard.md"),
        "---\nid: t-state-guard\ntitle: Guarded\ntype: ticket\nowner: alice\nstatus: draft\n---\n\nBody.\n",
    )?;
    let unset_status = patch(
        &engine,
        "t-state-guard",
        vec![PatchOp::Unset {
            field: "status".into(),
        }],
    )
    .unwrap_err();
    assert_eq!(unset_status.code, ErrorCode::ValidationFailed);
    assert_eq!(unset_status.violations()[0].field, "status");

    let null_status = patch(
        &engine,
        "t-state-guard",
        vec![PatchOp::Set {
            field: "status".into(),
            value: serde_json::Value::Null,
        }],
    )
    .unwrap_err();
    assert_eq!(null_status.code, ErrorCode::ValidationFailed);

    // 4. Legacy unknown-state escape hatch: `status: backlog_v1` can transition to declared `draft`.
    std::fs::write(
        kb_dir.join("tickets/t-legacy-state.md"),
        "---\nid: t-legacy-state\ntitle: Legacy State\ntype: ticket\nowner: alice\nstatus: backlog_v1\n---\n\nFirst. ^dup\n\nSecond. ^dup\n",
    )?;
    let bad_escape = patch(
        &engine,
        "t-legacy-state",
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("still_bogus"),
        }],
    )
    .unwrap_err();
    assert_eq!(bad_escape.code, ErrorCode::ValidationFailed);

    patch(
        &engine,
        "t-legacy-state",
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("draft"),
        }],
    )?;
    let fixed_raw = std::fs::read_to_string(kb_dir.join("tickets/t-legacy-state.md"))?;
    assert!(fixed_raw.contains("status: draft\n"));

    // 5. `section` on duplicate `^block-id` fails with colliding line numbers.
    let dup_sec = engine
        .execute(Request::Section(SectionRequest {
            kb: None,
            id: "t-legacy-state".into(),
            heading: None,
            block: Some("^dup".into()),
        }))
        .unwrap_err();
    assert_eq!(dup_sec.code, ErrorCode::ValidationFailed);
    assert!(dup_sec.message.contains("ambiguous duplicate block id"));
    Ok(())
}
