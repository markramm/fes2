#![allow(clippy::unwrap_used)]

use chrono::{TimeZone, Utc};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, KbSchema, LintRequest, MetaAppendRequest,
    MetaKind, OrientRequest, Outcome, PatchOp, PatchRequest, QueueBoardRequest, QueueParkRequest,
    QueuePulseRequest, QueueRetestDueRequest, QueueReviewRequest, QueueSubmitRequest, Request,
    ReviewVerdict, RpcEnvelope,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const GATED_KB_YAML: &str = r#"version: 2
name: gated
relations:
  blocked_by: { inverse: blocks }
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: done
        assignee: assignee
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        board:
          lanes:
            - { name: Proposed, states: [proposed] }
            - { name: Ready, states: [accepted] }
            - { name: In Progress, states: [in_progress], include_active_leases: true }
            - { name: Review, states: [review] }
            - { name: Done, states: [done] }
          gates:
            ready: [no_unresolved_blockers, "has_section:Acceptance Criteria"]
            review: ["has_field:summary", "has_meta:verification"]
            done: ["has_meta:work_log", "has_section:Rollout", lint_clean]
    state_machine:
      field: status
      initial: proposed
      settled: [done]
      states: [proposed, accepted, in_progress, review, done]
    fields:
      status: { type: select, options: [proposed, accepted, in_progress, review, done], default: proposed, required: true }
      assignee: { type: text }
      blocked_by: { type: ref_list, target_types: [task], inverse: blocks }
      parked_awaiting: { type: text }
      retest_after: { type: date }
"#;

fn init_sw_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some("sw".to_owned()),
        template: InitTemplate::Software,
    }))
    .unwrap();
    eng
}

fn create_entry(
    eng: &Engine,
    entry_type: &str,
    id: &str,
    summary: Option<&str>,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) -> Result<Outcome, fes2_model::FesError> {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: summary.map(str::to_owned),
        tags: Vec::new(),
        fields,
        body: body.to_owned(),
        dry_run: false,
    }))
}

fn patch_ops(eng: &Engine, id: &str, ops: Vec<PatchOp>) -> Result<Outcome, fes2_model::FesError> {
    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: id.into(),
        expect_hash: None,
        reason: None,
        ops,
        ..Default::default()
    }))
}

fn append_meta(
    eng: &Engine,
    id: &str,
    kind: MetaKind,
    source_ref: Option<&str>,
    verdict: Option<&str>,
    note: &str,
) {
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: id.into(),
        kind,
        author: "tester".into(),
        target: "entry".into(),
        quote: None,
        source_ref: source_ref.map(str::to_owned),
        scope: None,
        verdict: verdict.map(str::to_owned),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: note.into(),
    }))
    .unwrap();
}

fn submit_req(id: &str, worker: &str) -> Request {
    Request::QueueSubmit(QueueSubmitRequest {
        kb: None,
        id: id.into(),
        worker_id: Some(worker.into()),
        note: Some("ready for review".into()),
        expect_hash: None,
        force: false,
    })
}

fn review_req(id: &str, verdict: ReviewVerdict, reviewer: &str, force: bool) -> Request {
    Request::QueueReview(QueueReviewRequest {
        kb: None,
        id: id.into(),
        verdict,
        reviewer: Some(reviewer.into()),
        reason: Some("review note".into()),
        expect_hash: None,
        force,
    })
}

#[test]
fn schema_rejects_unknown_board_gates_keys_and_accepts_ready_review_done() {
    assert!(KbSchema::parse_yaml(GATED_KB_YAML).is_ok());

    let bad_key = GATED_KB_YAML.replace("done:", "approve:");
    let err = KbSchema::parse_yaml(&bad_key).unwrap_err();
    assert_eq!(err.code, ErrorCode::SchemaMismatch);
    assert!(err.message.contains("approve"), "{}", err.message);
    assert!(
        err.message.contains("ready, review, done"),
        "{}",
        err.message
    );

    let bad_shape = GATED_KB_YAML.replace(
        "            ready: [no_unresolved_blockers, \"has_section:Acceptance Criteria\"]",
        "            ready: no_unresolved_blockers",
    );
    assert_eq!(
        KbSchema::parse_yaml(&bad_shape).unwrap_err().code,
        ErrorCode::SchemaMismatch
    );
}

fn init_gated_kb(tmp: &TempDir) -> Engine {
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), GATED_KB_YAML).unwrap();
    Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"))
}

#[test]
fn submit_enforces_blockers_and_ready_review_gates() {
    let tmp = TempDir::new().unwrap();
    let eng = init_gated_kb(&tmp);
    create_entry(
        &eng,
        "task",
        "blocker-1",
        Some("Blocker"),
        BTreeMap::from([("status".into(), json!("proposed"))]),
        "## Acceptance Criteria\n- done\n",
    )
    .unwrap();
    create_entry(
        &eng,
        "task",
        "t-work",
        None,
        BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("blocked_by".into(), json!(["blocker-1"])),
        ]),
        "No sections yet.\n",
    )
    .unwrap();

    let err = eng.execute(submit_req("t-work", "dev-1")).unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(err.message.contains("blocker-1"), "{}", err.message);

    patch_ops(
        &eng,
        "blocker-1",
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("done"),
        }],
    )
    .unwrap();
    let err = eng.execute(submit_req("t-work", "dev-1")).unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(err.message.contains("has_section:Acceptance Criteria"));
    assert!(err.message.contains("has_field:summary"));
    assert!(err.message.contains("has_meta:verification"));

    patch_ops(
        &eng,
        "t-work",
        vec![
            PatchOp::Set {
                field: "summary".into(),
                value: json!("Implemented work"),
            },
            PatchOp::AppendSection {
                heading: "Acceptance Criteria".into(),
                content: "- verified\n".into(),
            },
        ],
    )
    .unwrap();
    append_meta(
        &eng,
        "t-work",
        MetaKind::Verification,
        Some("https://example.org/test-log"),
        Some("verified"),
        "Tests pass",
    );
    let Outcome::Lease(sub) = eng.execute(submit_req("t-work", "dev-1")).unwrap() else {
        panic!("expected Lease");
    };
    assert_eq!(sub.action, "transition:review");
}

#[test]
fn review_approve_enforces_done_gates_and_reviewer_independence() {
    let tmp = TempDir::new().unwrap();
    let eng = init_gated_kb(&tmp);
    create_entry(
        &eng,
        "task",
        "t-work",
        Some("Implemented work"),
        BTreeMap::from([("status".into(), json!("accepted"))]),
        "## Acceptance Criteria\n- verified\n",
    )
    .unwrap();
    append_meta(
        &eng,
        "t-work",
        MetaKind::Verification,
        Some("https://example.org/test-log"),
        Some("verified"),
        "Tests pass",
    );
    eng.execute(submit_req("t-work", "dev-1")).unwrap();

    for same_actor in ["dev-1", "DEV-1"] {
        let err = eng
            .execute(review_req(
                "t-work",
                ReviewVerdict::Approved,
                same_actor,
                false,
            ))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::TransitionDenied);
        assert!(err.message.contains("self-approve"), "{}", err.message);
    }

    let err = eng
        .execute(review_req(
            "t-work",
            ReviewVerdict::Approved,
            "rev-1",
            false,
        ))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(err.message.contains("has_section:Rollout"));

    patch_ops(
        &eng,
        "t-work",
        vec![PatchOp::AppendSection {
            heading: "Rollout".into(),
            content: "- Shipped\n".into(),
        }],
    )
    .unwrap();
    let Outcome::QueueReview(approved) = eng
        .execute(review_req(
            "t-work",
            ReviewVerdict::Approved,
            "rev-1",
            false,
        ))
        .unwrap()
    else {
        panic!("expected QueueReview");
    };
    assert_eq!(approved.to_status, "done");

    create_entry(
        &eng,
        "task",
        "t-manual",
        Some("Manual review"),
        BTreeMap::from([
            ("status".into(), json!("review")),
            ("assignee".into(), json!("dev-2")),
        ]),
        "## Acceptance Criteria\n- ok\n\n## Rollout\n- ok\n",
    )
    .unwrap();
    append_meta(&eng, "t-manual", MetaKind::WorkLog, None, None, "work done");
    assert_eq!(
        eng.execute(review_req(
            "t-manual",
            ReviewVerdict::Approved,
            "dev-2",
            false
        ))
        .unwrap_err()
        .code,
        ErrorCode::TransitionDenied
    );
    let Outcome::QueueReview(forced) = eng
        .execute(review_req(
            "t-manual",
            ReviewVerdict::Approved,
            "dev-2",
            true,
        ))
        .unwrap()
    else {
        panic!("expected QueueReview");
    };
    assert_eq!(forced.to_status, "done");
}

fn create_backlog(eng: &Engine, id: &str, extra: &[(&str, serde_json::Value)]) {
    let mut fields = BTreeMap::from([
        ("kind".into(), json!("feature")),
        ("status".into(), json!("accepted")),
    ]);
    for (k, v) in extra {
        fields.insert((*k).to_owned(), v.clone());
    }
    create_entry(eng, "backlog_item", id, None, fields, "Body.\n").unwrap();
}

#[test]
fn default_software_template_submit_rejects_unresolved_blocked_by() {
    let tmp = TempDir::new().unwrap();
    let eng = init_sw_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));
    create_backlog(&eng, "b-open", &[]);
    create_backlog(&eng, "b-child", &[("blocked_by", json!(["b-open"]))]);
    let err = eng.execute(submit_req("b-child", "dev-1")).unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);
    assert!(err.message.contains("b-open"), "{}", err.message);
}

#[test]
fn date_validation_in_create_patch_lint_and_select_expected_options() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = init_sw_kb(&kb_dir, &tmp.path().join("cache"));

    // Invalid dates fail create cleanly with format hint in violations and text message.
    for bad in ["not-a-date", "12/17/2026", "2026-02-30", "2026-1-5", ""] {
        let err = create_entry(
            &eng,
            "adr",
            "adr-bad",
            None,
            BTreeMap::from([("date".into(), json!(bad))]),
            "Body.\n",
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::ValidationFailed, "bad={bad:?}");
        assert!(err.message.contains("YYYY-MM-DD (or RFC3339 timestamp)"));
        assert!(err.violations().iter().any(|v| v.field == "date"
            && v.expected.as_deref() == Some("YYYY-MM-DD (or RFC3339 timestamp)")));
    }

    // Valid YYYY-MM-DD and RFC3339 pass create.
    for (id, dt) in [
        ("adr-ymd", "2026-12-17"),
        ("adr-rfc", "2026-12-17T08:30:00Z"),
    ] {
        create_entry(
            &eng,
            "adr",
            id,
            None,
            BTreeMap::from([("date".into(), json!(dt))]),
            "Body.\n",
        )
        .unwrap();
    }

    // Missing required select field emits allowed options (not "Select").
    let missing_kind = create_entry(
        &eng,
        "backlog_item",
        "b-nokind",
        None,
        BTreeMap::from([("status".into(), json!("accepted"))]),
        "Body.\n",
    )
    .unwrap_err();
    assert_eq!(missing_kind.code, ErrorCode::ValidationFailed);
    let expected_opts = "milestone | feature | bug | spike | refactor | docs";
    let kind_v = missing_kind
        .violations()
        .iter()
        .find(|v| v.field == "kind")
        .unwrap();
    assert_eq!(kind_v.expected.as_deref(), Some(expected_opts));
    assert!(missing_kind.message.contains(expected_opts));

    // Invalid date fails patch and hand-edited bad date on disk fails lint.
    create_backlog(&eng, "b-date", &[("kind", json!("bug"))]);
    let patch_err = patch_ops(
        &eng,
        "b-date",
        vec![PatchOp::Set {
            field: "retest_after".into(),
            value: json!("12/17/2026"),
        }],
    )
    .unwrap_err();
    assert_eq!(patch_err.code, ErrorCode::ValidationFailed);
    assert!(patch_err.message.contains("YYYY-MM-DD"));

    let bad_path = kb_dir.join("backlog").join("b-date.md");
    let raw = std::fs::read_to_string(&bad_path).unwrap();
    let edited = raw.replacen(
        "status: accepted\n",
        "status: accepted\nretest_after: not-a-date\n",
        1,
    );
    std::fs::write(&bad_path, edited).unwrap();
    let Outcome::Lint(lint) = eng
        .execute(Request::Lint(LintRequest {
            rules: vec!["schema_validation".into()],
            ..LintRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    assert!(lint
        .findings
        .iter()
        .any(|f| f.id.as_deref() == Some("b-date") && f.message.contains("YYYY-MM-DD")));
}

#[test]
fn board_preserves_declared_lane_order_and_surfaces_parked_metadata() {
    let tmp = TempDir::new().unwrap();
    let eng = init_sw_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    create_backlog(&eng, "b-parked", &[]);
    eng.execute(Request::QueuePark(QueueParkRequest {
        kb: None,
        id: "b-parked".into(),
        worker_id: Some("w1".into()),
        awaiting: "api-key".into(),
        retest_after: Some("2020-01-01".into()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();

    let Outcome::QueueBoard(board) = eng
        .execute(Request::QueueBoard(QueueBoardRequest {
            include_settled: true,
            ..QueueBoardRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    let expected_order = vec!["Proposed", "Ready", "In Progress", "Review", "Done"];
    assert_eq!(board.lane_order, expected_order);
    let ordered_keys: Vec<&str> = board.ordered_lanes().iter().map(|(k, _)| *k).collect();
    assert_eq!(ordered_keys, expected_order);

    let json_raw = serde_json::to_string(&board).unwrap();
    let idx_prop = json_raw.find("\"Proposed\":").unwrap();
    let idx_ready = json_raw.find("\"Ready\":").unwrap();
    let idx_prog = json_raw.find("\"In Progress\":").unwrap();
    let idx_rev = json_raw.find("\"Review\":").unwrap();
    let idx_done = json_raw.find("\"Done\":").unwrap();
    assert!(
        idx_prop < idx_ready && idx_ready < idx_prog && idx_prog < idx_rev && idx_rev < idx_done
    );

    let ready_items = &board.lanes["Ready"];
    assert_eq!(ready_items.len(), 1);
    assert!(ready_items[0].parked);
    assert_eq!(ready_items[0].parked_awaiting.as_deref(), Some("api-key"));
    assert_eq!(ready_items[0].retest_after.as_deref(), Some("2020-01-01"));

    // QueueRetestDue roundtrips cleanly over RpcEnvelope JSON without duplicate keys.
    let retest_out = eng
        .execute(Request::QueueRetestDue(QueueRetestDueRequest {
            kb: None,
            undated: false,
            limit: 10,
        }))
        .unwrap();
    let encoded = serde_json::to_string(&RpcEnvelope::success(retest_out)).unwrap();
    assert!(RpcEnvelope::from_json_str(&encoded).unwrap().ok);
}

#[test]
fn software_orient_profiles_surface_challenges_and_pulse_accepts_iso_date() {
    let tmp = TempDir::new().unwrap();
    let eng = init_sw_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    create_backlog(&eng, "b-contested", &[("kind", json!("bug"))]);
    append_meta(
        &eng,
        "b-contested",
        MetaKind::Challenge,
        None,
        None,
        "Race condition on restart",
    );

    for profile in ["dev", "reviewer"] {
        let Outcome::Orient(orient) = eng
            .execute(Request::Orient(OrientRequest {
                profile: Some(profile.into()),
                id: Some("b-contested".into()),
                ..OrientRequest::default()
            }))
            .unwrap()
        else {
            panic!("expected Orient");
        };
        let focal = orient.focal_entry.as_ref().unwrap();
        let has_challenge = focal.meta_tail.iter().any(|m| {
            m.record.kind == MetaKind::Challenge && m.record.note.contains("Race condition")
        });
        assert!(has_challenge, "profile={profile} should surface challenge");
    }

    let parsed_date = QueuePulseRequest::parse_since("2026-12-17").unwrap();
    assert_eq!(
        parsed_date,
        Utc.with_ymd_and_hms(2026, 12, 17, 0, 0, 0).unwrap()
    );
    let req_from_json: QueuePulseRequest =
        serde_json::from_value(json!({ "since": "2020-01-01", "limit": 10 })).unwrap();
    let Outcome::QueuePulse(pulse) = eng.execute(Request::QueuePulse(req_from_json)).unwrap()
    else {
        panic!("expected QueuePulse");
    };
    assert!(!pulse.recent_meta.is_empty());

    let bad_err = QueuePulseRequest::parse_since("yesterday").unwrap_err();
    assert_eq!(bad_err.code, ErrorCode::InvalidArgument);
    assert!(bad_err.message.contains("2026-12-17"));
    assert!(bad_err.message.contains("2026-12-17T00:00:00Z"));
}
