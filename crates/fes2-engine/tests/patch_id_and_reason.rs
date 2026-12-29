//! `patch` does not change an entry's id, and records the reason given for a new status.

#![allow(clippy::expect_used)]

use fes2_engine::Engine;
use fes2_model::{
    ErrorCode, FesError, MetaKind, MetaListRequest, MetaRecord, Outcome, PatchOp, PatchRequest,
    QueueTransitionRequest, Request,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KB_YAML: &str = r#"version: 2
name: desk
types:
  note:
    fields: {}
  ticket:
    protocols: { claimable: { state: status, dispatchable_states: [ready] } }
    fields:
      status: { type: select, options: [ready, doing, done, dropped], default: ready }
    state_machine:
      field: status
      initial: ready
      settled: [done, dropped]
      states: [ready, doing, done, dropped]
      transitions:
        - { from: ready, to: [doing] }
        - { from: ready, to: [dropped], reason_required: true }
        - { from: doing, to: [done] }
"#;

fn setup(kb_yaml: &str) -> TestResult<(TempDir, PathBuf, Engine)> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("desk");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(kb.join("kb.yaml"), kb_yaml)?;
    let engine = Engine::new(&kb).with_cache_dir(tmp.path().join("cache"));
    Ok((tmp, kb, engine))
}

fn write_note(kb: &Path, rel: &str, id_line: &str) -> std::io::Result<()> {
    std::fs::write(
        kb.join(rel),
        format!("---\n{id_line}title: T\ntype: note\n---\n\nBody.\n"),
    )
}

fn write_ticket(kb: &Path, id: &str) -> std::io::Result<()> {
    std::fs::write(
        kb.join(format!("{id}.md")),
        format!("---\nid: {id}\ntitle: T\ntype: ticket\nstatus: ready\n---\n\nBody.\n"),
    )
}

fn patch(engine: &Engine, req: PatchRequest) -> Result<bool, FesError> {
    let out = engine.execute(Request::Patch(req))?;
    let Outcome::Write(written) = out else {
        return Err(FesError::new(ErrorCode::IoError, format!("{out:?}")));
    };
    Ok(written.changed)
}

fn set_id(engine: &Engine, target: &str, id: Value) -> Result<bool, FesError> {
    patch(
        engine,
        PatchRequest {
            id: target.into(),
            ops: vec![PatchOp::Set {
                field: "id".into(),
                value: id,
            }],
            ..PatchRequest::default()
        },
    )
}

fn set_status(id: &str, to: &str, reason: Option<&str>) -> PatchRequest {
    PatchRequest {
        id: id.into(),
        reason: reason.map(str::to_owned),
        ops: vec![PatchOp::Set {
            field: "status".into(),
            value: json!(to),
        }],
        ..PatchRequest::default()
    }
}

fn work_log(engine: &Engine, id: &str) -> TestResult<Vec<MetaRecord>> {
    let out = engine.execute(Request::MetaList(MetaListRequest {
        kb: None,
        id: id.into(),
        kind: Some(MetaKind::WorkLog),
        stale_only: false,
    }))?;
    let Outcome::Meta(meta) = out else {
        return Err(format!("{out:?}").into());
    };
    Ok(meta.records.into_iter().map(|r| r.record).collect())
}

#[test]
fn patch_refuses_a_new_id_and_writes_nothing() -> TestResult {
    let (_tmp, kb, engine) = setup(KB_YAML)?;
    write_note(&kb, "river.md", "id: river\n")?;
    write_note(&kb, "lake.md", "id: lake\n")?;
    let before = std::fs::read(kb.join("river.md"))?;

    for id in [json!("lake"), json!("unused"), json!("Bad ID!")] {
        let err = set_id(&engine, "river", id.clone()).expect_err("a new id is refused");
        assert_eq!(err.code, ErrorCode::ValidationFailed, "{id}");
        assert_eq!(err.violations()[0].field, "id");
        assert_eq!(err.violations()[0].expected.as_deref(), Some("river"));
        assert_eq!(std::fs::read(kb.join("river.md"))?, before, "{id}");
    }
    Ok(())
}

#[test]
fn patch_may_write_down_the_id_a_file_already_has() -> TestResult {
    let (_tmp, kb, engine) = setup(KB_YAML)?;
    write_note(&kb, "river.md", "id: river\n")?;
    write_note(&kb, "lake.md", "")?;

    assert!(!set_id(&engine, "river", json!("river"))?);
    assert!(set_id(&engine, "lake", json!("lake"))?);
    assert!(std::fs::read_to_string(kb.join("lake.md"))?.contains("\nid: lake\n"));

    write_note(&kb, "pond.md", "")?;
    let err = set_id(&engine, "pond", json!("lake")).expect_err("another entry's id");
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    Ok(())
}

/// Two files with one id is an error that `lint` reports, and `patch` by path is how to repair it.
#[test]
fn patch_by_path_gives_one_of_two_files_with_the_same_id_an_unused_one() -> TestResult {
    let (_tmp, kb, engine) = setup(KB_YAML)?;
    write_note(&kb, "one.md", "id: river\n")?;
    write_note(&kb, "two.md", "id: river\n")?;
    write_note(&kb, "lake.md", "id: lake\n")?;

    for id in ["lake", "LAKE", "River", "Bad ID!"] {
        let err = set_id(&engine, "two.md", json!(id)).expect_err("taken or invalid");
        assert_eq!(err.code, ErrorCode::ValidationFailed, "{id}");
    }
    assert!(set_id(&engine, "two.md", json!("stream"))?);
    assert!(std::fs::read_to_string(kb.join("two.md"))?.contains("\nid: stream\n"));

    let err = set_id(&engine, "two.md", json!("brook")).expect_err("no longer a duplicate");
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    Ok(())
}

#[test]
fn patch_records_the_reason_for_a_new_status_as_a_queue_transition_does() -> TestResult {
    let (_tmp, kb, engine) = setup(KB_YAML)?;
    write_ticket(&kb, "by-patch")?;
    write_ticket(&kb, "by-queue")?;

    patch(
        &engine,
        set_status("by-patch", "dropped", Some(" no budget ")),
    )?;
    let by_queue: QueueTransitionRequest = serde_json::from_value(json!({
        "id": "by-queue", "to_status": "dropped", "reason": " no budget ",
    }))?;
    engine.execute(Request::QueueTransition(by_queue))?;

    let (patched, queued) = (
        work_log(&engine, "by-patch")?,
        work_log(&engine, "by-queue")?,
    );
    assert_eq!((patched.len(), queued.len()), (1, 1));
    assert_eq!(patched[0].note, "ready -> dropped: no budget");
    assert_eq!(patched[0].data["reason"], json!("no budget"));
    assert_eq!(
        patched[0].data["transition"],
        json!({"from": "ready", "to": "dropped"})
    );
    assert_eq!(patched[0].note, queued[0].note);
    assert_eq!(patched[0].data, queued[0].data);
    assert_eq!(patched[0].author, queued[0].author);
    Ok(())
}

#[test]
fn patch_records_no_reason_when_no_status_change_was_written() -> TestResult {
    let (_tmp, kb, engine) = setup(KB_YAML)?;
    write_ticket(&kb, "t")?;

    let preview = PatchRequest {
        dry_run: true,
        ..set_status("t", "dropped", Some("no budget"))
    };
    patch(&engine, preview)?;
    patch(&engine, set_status("t", "ready", Some("already there")))?;
    patch(&engine, set_status("t", "dropped", None)).expect_err("a reason is required");
    patch(&engine, set_status("t", "doing", None))?;
    assert_eq!(work_log(&engine, "t")?, []);
    Ok(())
}

/// A ledger in a format this version cannot write would lose the reason after the file changed.
#[test]
fn patch_refuses_a_reason_it_cannot_record_before_it_changes_the_file() -> TestResult {
    let (_tmp, kb, engine) = setup(&format!("{KB_YAML}meta_format_version: 99\n"))?;
    write_ticket(&kb, "t")?;
    let before = std::fs::read(kb.join("t.md"))?;

    let err = patch(&engine, set_status("t", "dropped", Some("no budget")))
        .expect_err("the ledger cannot be written");
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert_eq!(std::fs::read(kb.join("t.md"))?, before);
    Ok(())
}
