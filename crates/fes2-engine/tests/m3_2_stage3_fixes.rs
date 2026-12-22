use fes2_engine::Engine;
use fes2_model::{CreateRequest, ErrorCode, LintRequest, Outcome, PatchOp, PatchRequest, Request};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const STAGE3_SCHEMA_YAML: &str = r#"version: 2
name: editorial
types:
  person:
    default_path: "people/{id}.md"
    fields:
      role: { type: text }

  source:
    default_path: "sources/{id}.md"
    fields:
      url: { type: text }

  pitch:
    default_path: "pitches/{id}.md"
    unique_while_open:
      path: ask.dedupe
      settled_states: [done]
    state_machine:
      field: status
      initial: draft
      settled: [done]
      states: [draft, ready, done]
      state_requirements:
        ready:
          - path: checks
            non_empty: false
            message: "checks array key must exist before ready"
    fields:
      status: { type: select, options: [draft, ready, done], default: draft, required: true }
      ask:
        type: object
        properties:
          dedupe: { type: text }
      owner_ref:
        type: object
        properties:
          lead: { type: ref, target_types: [person] }
      checks:
        type: list
        items:
          type: object
          properties:
            reviewer: { type: ref, target_types: [person] }
            sources: { type: ref_list, target_types: [source] }
      related_sources: { type: ref_list, target_types: [source] }
"#;

fn setup_kb() -> TestResult<(TempDir, Engine)> {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(kb_dir.join("kb.yaml"), STAGE3_SCHEMA_YAML)?;
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "person".into(),
        id: Some("alice".into()),
        title: "Alice".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("role".into(), json!("editor"))]),
        body: "Editor.".into(),
        dry_run: false,
    }))?;
    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "source".into(),
        id: Some("sec-filing".into()),
        title: "SEC Filing".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("url".into(), json!("https://example.org/1"))]),
        body: "Primary doc.".into(),
        dry_run: false,
    }))?;
    Ok((tmp, engine))
}

#[test]
fn nested_ref_target_types_are_checked_by_lint_and_ref_list_rejects_non_strings() -> TestResult {
    let (_tmp, engine) = setup_kb()?;

    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "pitch".into(),
        id: Some("pitch-bad-nested-ref".into()),
        title: "Bad Nested Ref".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("owner_ref".into(), json!({"lead": "sec-filing"})),
            (
                "checks".into(),
                json!([{"reviewer": "sec-filing", "sources": ["alice"]}]),
            ),
        ]),
        body: "Body.".into(),
        dry_run: false,
    }))?;

    let Outcome::Lint(lint) = engine.execute(Request::Lint(LintRequest {
        kb: None,
        rules: vec!["schema_validation".into()],
        min_severity: None,
        limit: None,
        permissive: false,
        summary: false,
        ungrouped: false,
    }))?
    else {
        panic!("expected Lint outcome");
    };
    let bad_fields: Vec<&str> = lint.findings.iter().map(|f| f.message.as_str()).collect();
    assert!(
        bad_fields.iter().any(|m| m.contains("owner_ref.lead")),
        "expected nested object ref violation, got {bad_fields:?}"
    );
    assert!(
        bad_fields.iter().any(|m| m.contains("checks[0].reviewer")),
        "expected list-of-object ref violation, got {bad_fields:?}"
    );
    assert!(
        bad_fields.iter().any(|m| m.contains("checks[0].sources")),
        "expected list-of-object ref_list violation, got {bad_fields:?}"
    );

    let err = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "pitch".into(),
            id: Some("pitch-bad-reflist".into()),
            title: "Bad RefList Elements".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("related_sources".into(), json!(["sec-filing", 123]))]),
            body: "Body.".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(
        err.violations()
            .iter()
            .any(|v| v.field == "related_sources[1]"),
        "expected index violation, got {:?}",
        err.violations()
    );

    Ok(())
}

#[test]
fn unique_while_open_conflict_has_violation_and_non_empty_false_allows_empty_list_on_create(
) -> TestResult {
    let (_tmp, engine) = setup_kb()?;

    engine.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "pitch".into(),
        id: Some("pitch-ready-empty".into()),
        title: "Ready With Empty List".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("status".into(), json!("ready")),
            ("checks".into(), json!([])),
            ("ask".into(), json!({"dedupe": "key-1"})),
        ]),
        body: "Body.".into(),
        dry_run: false,
    }))?;

    let conflict = engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "pitch".into(),
            id: Some("pitch-dup".into()),
            title: "Dup".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("ask".into(), json!({"dedupe": "key-1"}))]),
            body: "Dup body.".into(),
            dry_run: false,
        }))
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);
    assert!(!conflict.retryable);
    assert!(
        conflict
            .violations()
            .iter()
            .any(|v| v.field == "ask.dedupe"),
        "expected FieldViolation on ask.dedupe, got {:?}",
        conflict.violations()
    );

    let Outcome::Write(patched) = engine.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "pitch-ready-empty".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::Append {
            field: "checks".into(),
            value: json!({"reviewer": "alice", "sources": ["sec-filing"]}),
        }],
        ..Default::default()
    }))?
    else {
        panic!("expected Write outcome");
    };
    assert!(patched.changed);

    let Outcome::Lint(clean_lint) = engine.execute(Request::Lint(LintRequest {
        kb: None,
        rules: vec!["schema_validation".into(), "duplicate_dedupe_key".into()],
        min_severity: None,
        limit: None,
        permissive: false,
        summary: false,
        ungrouped: false,
    }))?
    else {
        panic!("expected Lint outcome");
    };
    assert_eq!(clean_lint.error_count, 0, "{:?}", clean_lint.findings);
    Ok(())
}
