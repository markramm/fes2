use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, FesError, LintRequest, Outcome, PatchOp, PatchRequest, Request,
    SchemaRequest,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const M3_2_KB_YAML: &str = r#"version: 2
name: editorial
description: "Generic editorial review packets and open ask queue."
types:
  pitch:
    description: "Editorial pitch with nested schedule and review verdicts"
    default_path: "pitches/{id}.md"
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
      extra_meta:
        type: object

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

fn setup_kb(tmp: &TempDir) -> TestResult<std::path::PathBuf> {
    let kb_dir = tmp.path().join("editorial");
    std::fs::create_dir_all(kb_dir.join("pitches"))?;
    std::fs::create_dir_all(kb_dir.join("asks"))?;
    std::fs::write(kb_dir.join("kb.yaml"), M3_2_KB_YAML)?;
    Ok(kb_dir)
}

fn create_entry(
    engine: &Engine,
    entry_type: &str,
    id: &str,
    title: &str,
    fields: BTreeMap<String, serde_json::Value>,
) -> Result<Outcome, FesError> {
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.into(),
        id: Some(id.into()),
        title: title.into(),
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
        dry_run: false,
    }))
}

#[test]
fn state_requirements_block_create_and_patch_until_satisfied() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = setup_kb(&tmp)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let err = create_entry(
        &engine,
        "pitch",
        "pitch-one",
        "Pitch One",
        BTreeMap::from([("status".into(), json!("ready"))]),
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

    create_entry(&engine, "pitch", "pitch-one", "Pitch One", BTreeMap::new())?;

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
    let tmp = TempDir::new()?;
    let kb_dir = setup_kb(&tmp)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let bad_obj = create_entry(
        &engine,
        "pitch",
        "bad-nested",
        "Bad Nested",
        BTreeMap::from([(
            "schedule".into(),
            json!({"window": "midnight", "rogue": 123}),
        )]),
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

    let bad_item = create_entry(
        &engine,
        "pitch",
        "bad-list-item",
        "Bad List Item",
        BTreeMap::from([("verdicts".into(), json!([{"pass": "fact_check"}]))]),
    )
    .unwrap_err();
    assert_eq!(bad_item.code, ErrorCode::ValidationFailed);
    assert_eq!(bad_item.violations()[0].field, "verdicts[0].verdict");

    create_entry(
        &engine,
        "pitch",
        "freeform-ok",
        "Freeform OK",
        BTreeMap::from([(
            "extra_meta".into(),
            json!({"arbitrary": "value", "count": 2}),
        )]),
    )?;

    std::fs::write(
        kb_dir.join("pitches/hand-edited.md"),
        "---\nid: hand-edited\ntitle: Hand Edited\ntype: pitch\nstatus: ready\nschedule:\n  window: invalid_slot\n---\n\nBody.\n",
    )?;
    let Outcome::Lint(lint) = engine.execute(Request::Lint(LintRequest {
        rules: vec!["schema_validation".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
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
    let tmp = TempDir::new()?;
    let kb_dir = setup_kb(&tmp)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    create_entry(
        &engine,
        "ask",
        "ask-1",
        "Confirm Primary Record",
        BTreeMap::from([(
            "ask".into(),
            json!({"dedupe": "verify:pitch-one:source-a", "owner": "editor"}),
        )]),
    )?;

    let dup_err = create_entry(
        &engine,
        "ask",
        "ask-2",
        "Duplicate Ask",
        BTreeMap::from([("ask".into(), json!({"dedupe": "verify:pitch-one:source-a"}))]),
    )
    .unwrap_err();
    assert_eq!(dup_err.code, ErrorCode::Conflict);
    assert!(
        dup_err.message.contains("ask-1"),
        "msg: {}",
        dup_err.message
    );
    assert!(
        dup_err
            .suggestion()
            .unwrap_or("")
            .contains("editorial:ask-1"),
        "suggestion: {:?}",
        dup_err.suggestion()
    );

    create_entry(
        &engine,
        "ask",
        "ask-other",
        "Other Ask",
        BTreeMap::from([("ask".into(), json!({"dedupe": "verify:other"}))]),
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
    create_entry(
        &engine,
        "ask",
        "ask-2",
        "Follow-up Ask",
        BTreeMap::from([("ask".into(), json!({"dedupe": "verify:pitch-one:source-a"}))]),
    )?;

    let reopen_err = patch_sets(&engine, "ask-1", vec![("status", json!("open"))]).unwrap_err();
    assert_eq!(reopen_err.code, ErrorCode::Conflict);
    assert!(reopen_err.message.contains("ask-2"));

    std::fs::write(
        kb_dir.join("asks/ask-manual-dup.md"),
        "---\nid: ask-manual-dup\ntitle: Manual Dup\ntype: ask\nstatus: waiting\nask:\n  dedupe: verify:pitch-one:source-a\n---\n\nDup.\n",
    )?;
    let Outcome::Lint(lint) = engine.execute(Request::Lint(LintRequest {
        rules: vec!["duplicate_dedupe_key".into()],
        ..LintRequest::default()
    }))?
    else {
        return Err("expected Lint".into());
    };
    assert_eq!(lint.error_count, 2, "findings: {:?}", lint.findings);
    assert!(lint
        .findings
        .iter()
        .all(|f| f.rule == "duplicate_dedupe_key"));
    Ok(())
}

#[test]
fn schema_exposes_state_requirements_nested_objects_and_unique_while_open() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = setup_kb(&tmp)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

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
