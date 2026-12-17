use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, FesError, LintRequest, Outcome, PatchOp, PatchRequest,
    QueueTransitionRequest, Request, SchemaRequest,
};
use serde_json::json;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const M3_2_KB_YAML: &str = r#"version: 2
name: editorial
description: "Generic editorial review packets and open ask queue."
types:
  person:
    description: "Editorial reviewer"
    default_path: "people/{id}.md"
    fields: { role: { type: text } }

  pitch:
    description: "Editorial pitch with nested schedule and review verdicts"
    default_path: "pitches/{id}.md"
    protocols: { claimable: { state: status, dispatchable_states: [ready] } }
    state_machine:
      field: status
      initial: draft
      settled: [published, archived]
      states: [draft, ready, published, archived]
      state_requirements:
        ready:
          - path: claim.summary
            message: "claim.summary is required before marking ready"
          - path: schedule.due_date
          - path: verdicts
            any_item_matches: { pass: fact_check, verdict: holds }
        published:
          - path: claim.summary
          - path: schedule.due_date
          - path: verdicts
            any_item_matches: { pass: fact_check, verdict: holds }
    fields:
      status: { type: select, options: [draft, ready, published, archived], default: draft, required: true }
      claim:
        type: object
        properties:
          summary: { type: text }
          confidence: { type: select, options: [low, medium, high] }
      schedule:
        type: object
        properties:
          due_date: { type: date, required: true }
          window: { type: select, options: [am, pm] }
      verdicts:
        type: list
        items:
          type: object
          properties:
            pass: { type: text, required: true }
            verdict: { type: select, options: [holds, fails], required: true }
            reviewer: { type: ref, target_types: [person] }
            evidence: { type: ref_list, target_types: [person] }
      extra_meta: { type: object }

  ticket:
    description: "Work item with explicit settled_states override on unique_while_open"
    default_path: "tickets/{id}.md"
    unique_while_open:
      path: dedupe
      settled_states: [closed]
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, done, closed]
    fields:
      status: { type: select, options: [open, done, closed], default: open, required: true }
      dedupe: { type: text, required: true }

  ask:
    description: "Typed human-ask queue with open-entry deduplication"
    default_path: "asks/{id}.md"
    unique_while_open:
      path: ask.dedupe
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, waiting, done, closed]
    fields:
      status: { type: select, options: [open, waiting, done, closed], default: open, required: true }
      ask:
        type: object
        required: true
        properties:
          dedupe: { type: text, required: true }
          owner: { type: text }
"#;

fn init_engine() -> TestResult<(TempDir, std::path::PathBuf, Engine)> {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("editorial");
    for sub in ["pitches", "asks", "people", "tickets"] {
        std::fs::create_dir_all(kb_dir.join(sub))?;
    }
    std::fs::write(kb_dir.join("kb.yaml"), M3_2_KB_YAML)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    Ok((tmp, kb_dir, engine))
}

fn create_with(
    engine: &Engine,
    entry_type: &str,
    id: &str,
    pairs: Vec<(&str, serde_json::Value)>,
) -> Result<Outcome, FesError> {
    let fields = pairs.into_iter().map(|(k, v)| (k.into(), v)).collect();
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.into(),
        id: Some(id.into()),
        title: id.into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "Body.".into(),
        dry_run: false,
    }))
}

fn patch_sets(
    engine: &Engine,
    id: &str,
    pairs: Vec<(&str, serde_json::Value)>,
) -> Result<Outcome, FesError> {
    let ops = pairs
        .into_iter()
        .map(|(field, value)| PatchOp::Set {
            field: field.into(),
            value,
        })
        .collect();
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
fn state_requirements_block_create_and_patch_until_satisfied() -> TestResult {
    let (_tmp, _kb_dir, engine) = init_engine()?;

    let err = create_with(
        &engine,
        "pitch",
        "pitch-one",
        vec![("status", json!("ready"))],
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    let paths: Vec<&str> = err.violations().iter().map(|v| v.field.as_str()).collect();
    assert!(paths.contains(&"claim.summary"), "violations: {paths:?}");
    assert!(
        paths.contains(&"schedule.due_date"),
        "violations: {paths:?}"
    );
    assert!(paths.contains(&"verdicts"), "violations: {paths:?}");
    assert!(err
        .violations()
        .iter()
        .any(|v| v.message.contains("claim.summary is required")));

    create_with(&engine, "pitch", "pitch-one", vec![])?;

    let patch_err = patch_sets(
        &engine,
        "pitch-one",
        vec![
            ("claim", json!({"summary": "Verified claim summary"})),
            ("schedule", json!({"due_date": "2026-12-20"})),
            (
                "verdicts",
                json!([{"pass": "fact_check", "verdict": "fails"}]),
            ),
            ("status", json!("ready")),
        ],
    )
    .unwrap_err();
    assert_eq!(patch_err.code, ErrorCode::ValidationFailed);
    assert_eq!(patch_err.violations().len(), 1);
    assert_eq!(patch_err.violations()[0].field, "verdicts");

    patch_sets(
        &engine,
        "pitch-one",
        vec![
            (
                "claim",
                json!({"summary": "Verified claim summary", "confidence": "high"}),
            ),
            (
                "schedule",
                json!({"due_date": "2026-12-20", "window": "am"}),
            ),
            (
                "verdicts",
                json!([
                    {"pass": "copy_edit", "verdict": "holds"},
                    {"pass": "fact_check", "verdict": "holds"}
                ]),
            ),
            ("status", json!("ready")),
        ],
    )?;

    let Outcome::Lint(lint) = engine.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint".into());
    };
    assert_eq!(lint.error_count, 0, "unexpected lint: {:?}", lint.findings);
    Ok(())
}

#[test]
fn nested_object_subschema_and_lint_parity_enforce_properties_and_freeform_objects() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    let bad_obj = create_with(
        &engine,
        "pitch",
        "bad-nested",
        vec![("schedule", json!({"window": "midnight", "rogue": 123}))],
    )
    .unwrap_err();
    assert_eq!(bad_obj.code, ErrorCode::ValidationFailed);
    let fields: Vec<&str> = bad_obj
        .violations()
        .iter()
        .map(|v| v.field.as_str())
        .collect();
    assert!(
        fields.contains(&"schedule.due_date"),
        "violations: {fields:?}"
    );
    assert!(
        fields.contains(&"schedule.window"),
        "violations: {fields:?}"
    );
    assert!(fields.contains(&"schedule.rogue"), "violations: {fields:?}");

    let bad_item = create_with(
        &engine,
        "pitch",
        "bad-list-item",
        vec![("verdicts", json!([{"pass": "fact_check"}]))],
    )
    .unwrap_err();
    assert_eq!(bad_item.code, ErrorCode::ValidationFailed);
    assert_eq!(bad_item.violations()[0].field, "verdicts[0].verdict");

    create_with(
        &engine,
        "pitch",
        "freeform-ok",
        vec![("extra_meta", json!({"arbitrary": "value", "count": 2}))],
    )?;

    std::fs::write(
        kb_dir.join("pitches/hand-edited.md"),
        "---\nid: hand-edited\ntitle: Hand Edited\ntype: pitch\nstatus: ready\nschedule:\n  window: invalid_slot\n---\n\nBody.\n",
    )?;
    let lint = lint_rule(&engine, "schema_validation")?;
    let finding = lint
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("hand-edited") && f.rule == "schema_validation")
        .ok_or("expected schema_validation finding on hand-edited entry")?;
    assert!(finding.message.contains("schedule.due_date"));
    assert!(finding.message.contains("schedule.window"));
    assert!(finding.message.contains("claim.summary"));
    Ok(())
}

#[test]
fn unique_while_open_blocks_duplicates_until_settled_and_lint_reports_existing() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    create_with(
        &engine,
        "ask",
        "ask-1",
        vec![(
            "ask",
            json!({"dedupe": "verify:pitch-one:source-a", "owner": "editor"}),
        )],
    )?;

    let dup_err = create_with(
        &engine,
        "ask",
        "ask-2",
        vec![("ask", json!({"dedupe": "verify:pitch-one:source-a"}))],
    )
    .unwrap_err();
    assert_eq!(dup_err.code, ErrorCode::Conflict);
    assert!(
        dup_err.message.contains("ask-1"),
        "msg: {}",
        dup_err.message
    );
    assert!(dup_err
        .suggestion()
        .unwrap_or("")
        .contains("editorial:ask-1"));

    create_with(
        &engine,
        "ask",
        "ask-other",
        vec![("ask", json!({"dedupe": "verify:other"}))],
    )?;
    let patch_dup = patch_sets(
        &engine,
        "ask-other",
        vec![("ask", json!({"dedupe": "verify:pitch-one:source-a"}))],
    )
    .unwrap_err();
    assert_eq!(patch_dup.code, ErrorCode::Conflict);
    assert!(patch_dup.message.contains("ask-1"));

    patch_sets(&engine, "ask-1", vec![("status", json!("done"))])?;
    create_with(
        &engine,
        "ask",
        "ask-2",
        vec![("ask", json!({"dedupe": "verify:pitch-one:source-a"}))],
    )?;

    let reopen_err = patch_sets(&engine, "ask-1", vec![("status", json!("open"))]).unwrap_err();
    assert_eq!(reopen_err.code, ErrorCode::Conflict);
    assert!(reopen_err.message.contains("ask-2"));

    std::fs::write(
        kb_dir.join("asks/ask-manual-dup.md"),
        "---\nid: ask-manual-dup\ntitle: Manual Dup\ntype: ask\nstatus: waiting\nask:\n  dedupe: verify:pitch-one:source-a\n---\n\nDup.\n",
    )?;
    let lint = lint_rule(&engine, "duplicate_dedupe_key")?;
    assert_eq!(lint.error_count, 2, "findings: {:?}", lint.findings);
    assert!(lint
        .findings
        .iter()
        .all(|f| f.rule == "duplicate_dedupe_key"));
    Ok(())
}

#[test]
fn schema_exposes_state_requirements_nested_objects_and_unique_while_open() -> TestResult {
    let (_tmp, _kb_dir, engine) = init_engine()?;

    let Outcome::Schema(schema) = engine.execute(Request::Schema(SchemaRequest { kb: None }))?
    else {
        return Err("expected Schema".into());
    };
    let kb = &schema.kbs[0];
    let pitch = &kb.types["pitch"];
    let sm = pitch
        .state_machine
        .as_ref()
        .ok_or("missing pitch state_machine")?;
    assert_eq!(sm.state_requirements["ready"].len(), 3);
    assert!(pitch.fields["schedule"].contains("due_date:Date (required)"));
    assert!(pitch.fields["verdicts"].contains("List[Object{"));

    let ask = &kb.types["ask"];
    let dedupe = ask
        .unique_while_open
        .as_ref()
        .ok_or("missing ask unique_while_open")?;
    assert_eq!(dedupe.path, "ask.dedupe");
    Ok(())
}

fn queue_transition(engine: &Engine, id: &str, to_status: &str) -> Result<Outcome, FesError> {
    engine.execute(Request::QueueTransition(QueueTransitionRequest {
        kb: None,
        id: id.into(),
        to_status: to_status.into(),
        worker_id: None,
        reason: None,
        expect_hash: None,
        release_lease: false,
        force: false,
    }))
}

fn lint_rule(engine: &Engine, rule: &str) -> TestResult<fes2_model::LintOutcome> {
    let Outcome::Lint(lint) = engine.execute(Request::Lint(LintRequest {
        rules: vec![rule.into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    Ok(lint)
}

#[test]
fn nested_list_of_object_edge_cases_cover_nulls_select_refs_and_open_objects() -> TestResult {
    let (_tmp, _kb_dir, engine) = init_engine()?;

    let bad = create_with(
        &engine,
        "pitch",
        "bad-nested-items",
        vec![
            ("schedule", json!({"due_date": null})),
            (
                "verdicts",
                json!([
                    {"verdict": "maybe", "reviewer": 42, "evidence": "not-an-array"},
                    {"pass": null, "verdict": "holds"},
                    null
                ]),
            ),
        ],
    )
    .unwrap_err();
    assert_eq!(bad.code, ErrorCode::ValidationFailed);
    let fields: Vec<&str> = bad.violations().iter().map(|v| v.field.as_str()).collect();
    for expected in [
        "schedule.due_date",
        "verdicts[0].pass",
        "verdicts[0].verdict",
        "verdicts[0].reviewer",
        "verdicts[0].evidence",
        "verdicts[1].pass",
        "verdicts[2]",
    ] {
        assert!(
            fields.contains(&expected),
            "missing {expected} in {fields:?}"
        );
    }

    create_with(
        &engine,
        "pitch",
        "open-and-null-ok",
        vec![
            ("claim", json!({"summary": null})),
            (
                "extra_meta",
                json!({"nested": {"k": [1, 2]}, "nullable": null}),
            ),
        ],
    )?;
    let bad_open = patch_sets(
        &engine,
        "open-and-null-ok",
        vec![("extra_meta", json!("bad"))],
    )
    .unwrap_err();
    assert_eq!(bad_open.code, ErrorCode::ValidationFailed);
    assert_eq!(bad_open.violations()[0].field, "extra_meta");
    Ok(())
}

#[test]
fn state_requirements_any_item_matches_across_create_patch_queue_and_lint() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    let split_verdicts = json!([
        {"pass": "fact_check", "verdict": "fails"},
        {"pass": "copy_edit", "verdict": "holds"}
    ]);
    for bad_verdicts in [
        json!([]),
        json!([{"pass": "copy_edit", "verdict": "holds"}]),
        split_verdicts.clone(),
    ] {
        let err = create_with(
            &engine,
            "pitch",
            "bad-ready",
            vec![
                ("status", json!("ready")),
                ("claim", json!({"summary": "Claim"})),
                ("schedule", json!({"due_date": "2026-12-20"})),
                ("verdicts", bad_verdicts),
            ],
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationFailed);
        assert_eq!(err.violations()[0].field, "verdicts");
    }

    create_with(
        &engine,
        "pitch",
        "pitch-queue",
        vec![
            ("claim", json!({"summary": "Claim"})),
            ("schedule", json!({"due_date": "2026-12-20"})),
            ("verdicts", json!([])),
        ],
    )?;
    for bad in [json!([]), split_verdicts.clone()] {
        let p_err = patch_sets(
            &engine,
            "pitch-queue",
            vec![("verdicts", bad), ("status", json!("ready"))],
        )
        .unwrap_err();
        assert_eq!(p_err.code, ErrorCode::ValidationFailed);
        assert_eq!(p_err.violations()[0].field, "verdicts");
    }
    patch_sets(&engine, "pitch-queue", vec![("verdicts", split_verdicts)])?;
    let qt_err = queue_transition(&engine, "pitch-queue", "ready").unwrap_err();
    assert_eq!(qt_err.code, ErrorCode::ValidationFailed);
    assert_eq!(qt_err.violations()[0].field, "verdicts");

    patch_sets(
        &engine,
        "pitch-queue",
        vec![(
            "verdicts",
            json!([
                {"pass": "fact_check", "verdict": "fails"},
                {"pass": "fact_check", "verdict": "holds"}
            ]),
        )],
    )?;
    queue_transition(&engine, "pitch-queue", "ready")?;

    std::fs::write(
        kb_dir.join("pitches/disk-empty-verdicts.md"),
        "---\nid: disk-empty-verdicts\ntitle: Disk Empty\ntype: pitch\nstatus: ready\nclaim:\n  summary: ok\nschedule:\n  due_date: '2026-12-20'\nverdicts: []\n---\n\nBody.\n",
    )?;
    let lint = lint_rule(&engine, "schema_validation")?;
    let f = lint
        .findings
        .iter()
        .find(|f| f.id.as_deref() == Some("disk-empty-verdicts"))
        .ok_or("expected lint finding on disk-empty-verdicts")?;
    assert!(f.message.contains("verdicts"), "{}", f.message);
    Ok(())
}

#[test]
fn unique_while_open_explicit_settled_states_and_lint_lifecycle() -> TestResult {
    let (_tmp, kb_dir, engine) = init_engine()?;

    create_with(
        &engine,
        "ticket",
        "ticket-1",
        vec![("dedupe", json!("k-1"))],
    )?;
    patch_sets(&engine, "ticket-1", vec![("status", json!("done"))])?;
    let locked = create_with(
        &engine,
        "ticket",
        "ticket-2",
        vec![("dedupe", json!("k-1"))],
    )
    .unwrap_err();
    assert_eq!(locked.code, ErrorCode::Conflict);

    patch_sets(&engine, "ticket-1", vec![("status", json!("closed"))])?;
    create_with(
        &engine,
        "ticket",
        "ticket-2",
        vec![("dedupe", json!("k-1"))],
    )?;
    create_with(
        &engine,
        "ticket",
        "ticket-3-closed",
        vec![("status", json!("closed")), ("dedupe", json!("k-1"))],
    )?;
    assert_eq!(lint_rule(&engine, "duplicate_dedupe_key")?.error_count, 0);

    let reopen_err = patch_sets(&engine, "ticket-1", vec![("status", json!("open"))]).unwrap_err();
    assert_eq!(reopen_err.code, ErrorCode::Conflict);
    assert!(
        reopen_err.message.contains("ticket-2"),
        "{}",
        reopen_err.message
    );

    std::fs::write(
        kb_dir.join("tickets/ticket-dup.md"),
        "---\nid: ticket-dup\ntitle: Dup\ntype: ticket\nstatus: open\ndedupe: k-1\n---\n\nDup.\n",
    )?;
    assert_eq!(lint_rule(&engine, "duplicate_dedupe_key")?.error_count, 2);
    Ok(())
}
