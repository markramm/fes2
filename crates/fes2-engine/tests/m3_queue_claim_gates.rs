#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, InitRequest, InitTemplate, LintRequest, OrientRequest, Outcome,
    Principal, QueueAsksRequest, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest,
    QueueParkRequest, QueueReadyRequest, QueueReleaseRequest, QueueRetestDueRequest,
    QueueReviewRequest, QueueSubmitRequest, QueueTransitionRequest, Request, ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

fn init_sw_kb(kb_dir: &Path, cache_dir: &Path, name: &str) -> Engine {
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.to_path_buf(),
        name: Some(name.to_owned()),
        template: InitTemplate::Software,
    }))
    .unwrap();
    eng
}

fn create_entry(
    eng: &Engine,
    entry_type: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn claim_req(id: &str, worker: &str, run_id: Option<&str>, ttl_secs: u64) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: run_id.map(str::to_owned),
        ttl_secs,
        durable: false,
    })
}

fn assert_all_queue_ops_protocol_not_bound(eng: &Engine, target: &str) {
    let requests = [
        claim_req(target, "w1", None, 300),
        Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: target.into(),
            worker_id: "w1".into(),
            ttl_secs: 300,
        }),
        Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: target.into(),
            worker_id: Some("w1".into()),
            force: false,
        }),
        Request::QueueTransition(QueueTransitionRequest {
            kb: None,
            id: target.into(),
            to_status: "accepted".into(),
            worker_id: Some("w1".into()),
            reason: None,
            expect_hash: None,
            release_lease: true,
            force: false,
        }),
        Request::QueuePark(QueueParkRequest {
            kb: None,
            id: target.into(),
            worker_id: Some("w1".into()),
            awaiting: "ops".into(),
            retest_after: None,
            expect_hash: None,
            force: false,
        }),
        Request::QueueSubmit(QueueSubmitRequest {
            kb: None,
            id: target.into(),
            worker_id: Some("w1".into()),
            note: None,
            expect_hash: None,
            force: false,
        }),
        Request::QueueReview(QueueReviewRequest {
            kb: None,
            id: target.into(),
            verdict: ReviewVerdict::Approved,
            reviewer: Some("r1".into()),
            reason: None,
            expect_hash: None,
            force: false,
        }),
        Request::Orient(OrientRequest {
            profile: Some(target.into()),
            claim_worker: Some("w1".into()),
            ..OrientRequest::default()
        }),
        Request::Orient(OrientRequest {
            profile: Some("dev".into()),
            id: Some(target.into()),
            claim_worker: Some("w1".into()),
            ..OrientRequest::default()
        }),
    ];
    for req in requests {
        let err = eng.execute(req).unwrap_err();
        assert_eq!(err.code, ErrorCode::ProtocolNotBound, "target={target}");
        assert_eq!(err.code.exit_category().exit_code(), 1);
    }
}

#[test]
fn protocol_not_bound_refuses_queue_ops_and_orient_claim_on_non_claimable_types() {
    let tmp = TempDir::new().unwrap();
    let eng = init_sw_kb(&tmp.path().join("kb"), &tmp.path().join("cache"), "sw");
    create_entry(&eng, "note", "plain-note", BTreeMap::new(), "Body.");
    create_entry(
        &eng,
        "adr",
        "adr-0001",
        BTreeMap::from([
            ("adr_number".into(), json!("0001")),
            ("status".into(), json!("proposed")),
            ("date".into(), json!("2026-12-01")),
        ]),
        "ADR body.",
    );
    assert_all_queue_ops_protocol_not_bound(&eng, "plain-note");
    assert_all_queue_ops_protocol_not_bound(&eng, "adr-0001");
}

fn seed_gated_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: gated
relations:
  blocked_by: { inverse: blocks }
  depends_on: { inverse: depended_on_by }
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        board:
          gates:
            ready: [no_unresolved_blockers, "has_section:Acceptance Criteria"]
    state_machine:
      field: status
      initial: proposed
      settled: [done, wont_do]
      states: [proposed, accepted, in_progress, review, done, wont_do]
    fields:
      status: { type: select, options: [proposed, accepted, in_progress, review, done, wont_do], default: proposed, required: true }
      blocked_by: { type: ref_list, target_types: [task], inverse: blocks }
      depends_on: { type: ref_list, target_types: [task], inverse: depended_on_by }
      parked_awaiting: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    let ok_body = "## Acceptance Criteria\n\n- Ready.\n";
    for (id, st) in [
        ("t-prop", "proposed"),
        ("t-done", "done"),
        ("t-wont", "wont_do"),
        ("t-rev", "review"),
    ] {
        create_entry(
            &eng,
            "task",
            id,
            BTreeMap::from([("status".into(), json!(st))]),
            ok_body,
        );
    }
    create_entry(
        &eng,
        "task",
        "t-blocked",
        BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("blocked_by".into(), json!(["t-prop"])),
        ]),
        ok_body,
    );
    create_entry(
        &eng,
        "task",
        "t-dep-blocked",
        BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("depends_on".into(), json!(["t-prop"])),
        ]),
        ok_body,
    );
    create_entry(
        &eng,
        "task",
        "t-parked",
        BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("parked_awaiting".into(), json!("ops-team")),
        ]),
        ok_body,
    );
    create_entry(
        &eng,
        "task",
        "t-missing-sec",
        BTreeMap::from([("status".into(), json!("accepted"))]),
        "No acceptance section.",
    );
    create_entry(
        &eng,
        "task",
        "t-ready",
        BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("blocked_by".into(), json!(["t-done"])),
        ]),
        ok_body,
    );
    eng
}

#[test]
fn claim_and_orient_claim_enforce_dispatchable_states_blockers_parked_and_ready_gates() {
    let tmp = TempDir::new().unwrap();
    let eng = seed_gated_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    for (id, expected) in [
        ("t-prop", ErrorCode::TransitionDenied),
        ("t-done", ErrorCode::TransitionDenied),
        ("t-wont", ErrorCode::TransitionDenied),
        ("t-rev", ErrorCode::TransitionDenied),
        ("t-blocked", ErrorCode::ValidationFailed),
        ("t-dep-blocked", ErrorCode::ValidationFailed),
        ("t-parked", ErrorCode::ValidationFailed),
        ("t-missing-sec", ErrorCode::ValidationFailed),
    ] {
        let e_claim = eng.execute(claim_req(id, "w1", None, 300)).unwrap_err();
        assert_eq!(e_claim.code, expected, "queue claim {id}: {e_claim}");
        let e_orient = eng
            .execute(Request::Orient(OrientRequest {
                profile: Some(id.into()),
                claim_worker: Some("w1".into()),
                ..OrientRequest::default()
            }))
            .unwrap_err();
        assert_eq!(e_orient.code, expected, "orient --claim {id}: {e_orient}");
    }

    let Outcome::QueueBoard(board) = eng
        .execute(Request::QueueBoard(QueueBoardRequest { kb: None }))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    assert!(board.active_leases.is_empty());

    let Outcome::Orient(o) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("t-ready".into()),
            claim_worker: Some("w1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(o.lease.as_ref().unwrap().worker_id, "w1");
}

#[test]
fn owner_checked_release_transition_park_and_idempotent_same_holder_reclaim() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = init_sw_kb(&kb_dir, &tmp.path().join("cache"), "sw");
    create_entry(
        &eng,
        "backlog_item",
        "t-own",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
        ]),
        "Body.",
    );

    let Outcome::Lease(c1) = eng
        .execute(claim_req("t-own", "w1", Some("run-1"), 300))
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert_eq!(c1.action, "claimed");
    let l1 = c1.lease.unwrap();

    let Outcome::Lease(c2) = eng.execute(claim_req("t-own", "w1", None, 900)).unwrap() else {
        panic!("expected Lease");
    };
    assert_eq!(c2.action, "renewed");
    let l2 = c2.lease.unwrap();
    assert_eq!(l2.claimed_at, l1.claimed_at);
    assert_eq!(l2.run_id.as_deref(), Some("run-1"));
    assert!(l2.expires_at > l1.expires_at);

    let Outcome::Orient(o_same) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("t-own".into()),
            claim_worker: Some("w1".into()),
            claim_ttl_secs: Some(1200),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(o_same.lease.as_ref().unwrap().worker_id, "w1");
    assert_eq!(
        eng.execute(claim_req("t-own", "w2", None, 300))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );

    let md_path = kb_dir.join("backlog").join("t-own.md");
    let before_bytes = std::fs::read(&md_path).unwrap();
    let w2 = Principal::local("w2");
    for req in [
        Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: "t-own".into(),
            worker_id: None,
            force: false,
        }),
        Request::QueueTransition(QueueTransitionRequest {
            kb: None,
            id: "t-own".into(),
            to_status: "review".into(),
            worker_id: None,
            reason: None,
            expect_hash: None,
            release_lease: true,
            force: false,
        }),
        Request::QueuePark(QueueParkRequest {
            kb: None,
            id: "t-own".into(),
            worker_id: None,
            awaiting: "ops".into(),
            retest_after: None,
            expect_hash: None,
            force: false,
        }),
    ] {
        assert_eq!(
            eng.execute_as(&w2, req).unwrap_err().code,
            ErrorCode::LeaseHeld
        );
    }
    assert_eq!(std::fs::read(&md_path).unwrap(), before_bytes);

    let Outcome::Lease(forced_rel) = eng
        .execute_as(
            &w2,
            Request::QueueRelease(QueueReleaseRequest {
                kb: None,
                id: "t-own".into(),
                worker_id: Some("w2".into()),
                force: true,
            }),
        )
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert_eq!(forced_rel.action, "released");
    assert!(forced_rel.lease.is_none());
}

const CUSTOM_SETTLED_YAML: &str = r#"version: 2
name: custom_settled
relations:
  blocked_by: { inverse: blocks }
types:
  ticket:
    default_path: "tickets/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [ready]
        effective_in_progress_state: active
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        board:
          gates:
            ready: [no_unresolved_blockers]
    state_machine:
      field: status
      initial: draft
      settled: [shipped, cancelled]
      states: [draft, ready, active, shipped, cancelled]
    fields:
      status: { type: select, options: [draft, ready, active, shipped, cancelled], default: draft, required: true }
      blocked_by: { type: ref_list, target_types: [ticket], inverse: blocks }
      parked_awaiting: { type: text }
      retest_after: { type: date }
"#;

fn ready_gate_lint_errors(eng: &Engine) -> usize {
    if let Outcome::Lint(l) = eng
        .execute(Request::Lint(LintRequest {
            rules: vec!["claimable_ready_gate".into()],
            ..LintRequest::default()
        }))
        .unwrap()
    {
        Some(l.error_count)
    } else {
        None
    }
    .unwrap()
}

fn ready_item_ids(eng: &Engine) -> Vec<String> {
    if let Outcome::QueueReady(r) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: None,
            limit: 10,
            include_future_retest: false,
        }))
        .unwrap()
    {
        Some(r.items.into_iter().map(|i| i.id).collect())
    } else {
        None
    }
    .unwrap()
}

#[test]
fn canonical_settled_states_drive_ready_blockers_asks_retest_and_lint() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), CUSTOM_SETTLED_YAML).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    create_entry(
        &eng,
        "ticket",
        "dep-1",
        BTreeMap::from([("status".into(), json!("draft"))]),
        "B.",
    );
    create_entry(
        &eng,
        "ticket",
        "work-1",
        BTreeMap::from([
            ("status".into(), json!("ready")),
            ("blocked_by".into(), json!(["dep-1"])),
        ]),
        "D.",
    );
    create_entry(
        &eng,
        "ticket",
        "shipped-parked",
        BTreeMap::from([
            ("status".into(), json!("shipped")),
            ("parked_awaiting".into(), json!("vendor")),
            ("retest_after".into(), json!("2020-01-01")),
        ]),
        "S.",
    );

    assert!(ready_item_ids(&eng).is_empty());
    assert_eq!(ready_gate_lint_errors(&eng), 1);

    let Outcome::QueueAsks(asks_out) = eng
        .execute(Request::QueueAsks(QueueAsksRequest {
            kb: None,
            for_actor: None,
            kind: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueAsks");
    };
    assert!(asks_out.items.is_empty());
    let Outcome::QueueRetestDue(due_out) = eng
        .execute(Request::QueueRetestDue(QueueRetestDueRequest {
            kb: None,
            undated: false,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueRetestDue");
    };
    assert!(due_out.items.is_empty());
    assert_eq!(
        eng.execute(claim_req("shipped-parked", "w1", None, 300))
            .unwrap_err()
            .code,
        ErrorCode::TransitionDenied
    );

    eng.execute(Request::QueueTransition(QueueTransitionRequest {
        kb: None,
        id: "dep-1".into(),
        to_status: "shipped".into(),
        worker_id: Some("w1".into()),
        reason: None,
        expect_hash: None,
        release_lease: true,
        force: false,
    }))
    .unwrap();
    assert_eq!(ready_gate_lint_errors(&eng), 0);
    assert_eq!(ready_item_ids(&eng), vec!["work-1"]);
}
