#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, OrientRequest,
    Outcome, PatchOp, PatchRequest, Principal, QueueBoardRequest, QueueCheckReadyRequest,
    QueueClaimRequest, QueueHeartbeatRequest, QueueParkRequest, QueuePullNextRequest,
    QueueReadyRequest, QueueReleaseRequest, QueueReviewRequest, QueueSubmitRequest, Request,
    ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

struct ClaimOnlyAuthz;

impl Authorizer for ClaimOnlyAuthz {
    fn permits(&self, _principal: &Principal, _kb: &str, cap: Capability) -> bool {
        matches!(cap, Capability::Read | Capability::Claim)
    }
}

fn init_sw_kb() -> (TempDir, PathBuf, PathBuf, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir.clone(),
        name: Some("proj".into()),
        template: InitTemplate::Software,
    }))
    .unwrap();
    (tmp, kb_dir, cache_dir, eng)
}

fn create_task(eng: &Engine, id: &str, status: &str) {
    create_task_in(eng, None, id, status, BTreeMap::new());
}

fn create_task_in(
    eng: &Engine,
    kb: Option<&str>,
    id: &str,
    status: &str,
    extra: BTreeMap<String, serde_json::Value>,
) {
    let mut fields = BTreeMap::from([
        ("kind".into(), json!("feature")),
        ("status".into(), json!(status)),
    ]);
    fields.extend(extra);
    eng.execute(Request::Create(CreateRequest {
        kb: kb.map(str::to_owned),
        entry_type: "backlog_item".into(),
        id: Some(id.into()),
        title: format!("Task {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "Body.".into(),
        dry_run: false,
    }))
    .unwrap();
}

fn orient_claim_req(id: &str, worker: &str) -> Request {
    Request::Orient(OrientRequest {
        kb: None,
        profile: None,
        id: Some(id.into()),
        budget_words: None,
        claim_worker: Some(worker.into()),
        claim_ttl_secs: Some(300),
        claim_durable: false,
        cold_copy: false,
        strip_sections: Vec::new(),
        from_index: false,
    })
}

fn patch_ops(eng: &Engine, id: &str, reason: Option<&str>, ops: Vec<PatchOp>) {
    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: id.into(),
        expect_hash: None,
        reason: reason.map(str::to_owned),
        ops,
        ..Default::default()
    }))
    .unwrap();
}

fn release_req(id: &str, worker: &str, force: bool) -> Request {
    Request::QueueRelease(QueueReleaseRequest {
        kb: None,
        id: id.into(),
        worker_id: Some(worker.into()),
        force,
    })
}

fn claim_req(id: &str, worker: &str, durable: bool) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: None,
        ttl_secs: Some(300),
        durable,
    })
}

fn ready_ids(eng: &Engine) -> Vec<String> {
    if let Outcome::QueueReady(r) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 20,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    {
        Some(r.items.into_iter().map(|i| i.id).collect())
    } else {
        None
    }
    .unwrap()
}

fn check_ready(eng: &Engine, id: &str) -> fes2_model::QueueCheckReadyOutcome {
    if let Outcome::QueueCheckReady(c) = eng
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: id.into(),
        }))
        .unwrap()
    {
        Some(c)
    } else {
        None
    }
    .unwrap()
}

fn get_field(eng: &Engine, id: &str, field: &str) -> Option<serde_json::Value> {
    if let Outcome::Entry(e) = eng
        .execute(Request::Get(GetRequest {
            id: id.into(),
            ..Default::default()
        }))
        .unwrap()
    {
        Some(e.fields.get(field).cloned())
    } else {
        None
    }
    .unwrap()
}

#[test]
fn durable_release_preserves_wal_lease_when_write_denied() {
    let (_tmp, kb_dir, cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-perm", "accepted");
    eng.execute(claim_req("t-perm", "w1", true)).unwrap();

    let restricted = Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .with_authorizer(Arc::new(ClaimOnlyAuthz));
    let err = restricted
        .execute_as(&Principal::local("w1"), release_req("t-perm", "w1", false))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);

    let chk = check_ready(&eng, "t-perm");
    assert!(
        chk.active_lease.is_some(),
        "WAL lease must remain intact when durable release fails authorization"
    );
    assert_eq!(chk.active_lease.as_ref().unwrap().worker_id, "w1");
}

#[test]
fn durable_park_unpark_allows_reclaim_without_stranding() {
    let (_tmp, _kb_dir, _cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-park", "accepted");
    eng.execute(claim_req("t-park", "w1", true)).unwrap();
    assert_eq!(
        get_field(&eng, "t-park", "status"),
        Some(json!("in_progress"))
    );
    assert_eq!(get_field(&eng, "t-park", "assignee"), Some(json!("w1")));

    eng.execute(Request::QueuePark(QueueParkRequest {
        kb: None,
        id: "t-park".into(),
        worker_id: Some("w1".into()),
        awaiting: "vendor-api".into(),
        retest_after: Some("2026-12-31".into()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();
    assert_eq!(get_field(&eng, "t-park", "status"), Some(json!("accepted")));
    assert_eq!(get_field(&eng, "t-park", "assignee"), None);

    patch_ops(
        &eng,
        "t-park",
        None,
        vec![
            PatchOp::Unset {
                field: "parked_awaiting".into(),
            },
            PatchOp::Unset {
                field: "retest_after".into(),
            },
        ],
    );
    assert_eq!(ready_ids(&eng), vec!["t-park"]);
    let claimed = eng.execute(claim_req("t-park", "w2", false)).unwrap();
    assert!(matches!(claimed, Outcome::Lease(ref l) if l.action == "claimed"));
}

#[test]
fn durable_claim_does_not_resurrect_after_review_or_manual_patch() {
    let (_tmp, _kb_dir, _cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-rev", "accepted");
    create_task(&eng, "t-man", "accepted");

    // Path A: durable claim -> submit -> review changes-requested -> w2 claims cleanly
    eng.execute(claim_req("t-rev", "w1", true)).unwrap();
    eng.execute(Request::QueueSubmit(QueueSubmitRequest {
        kb: None,
        id: "t-rev".into(),
        worker_id: Some("w1".into()),
        note: Some("ready".into()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();
    eng.execute(Request::QueueReview(QueueReviewRequest {
        kb: None,
        id: "t-rev".into(),
        verdict: ReviewVerdict::ChangesRequested,
        reviewer: Some("rev1".into()),
        reason: Some("fix edge".into()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();
    assert_eq!(get_field(&eng, "t-rev", "status"), Some(json!("accepted")));
    eng.execute(claim_req("t-rev", "w2", false)).unwrap();

    // Path B: durable claim -> manual patch to review -> manual patch back to in_progress
    eng.execute(claim_req("t-man", "w1", true)).unwrap();
    patch_ops(
        &eng,
        "t-man",
        Some("manual review"),
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("review"),
        }],
    );
    patch_ops(
        &eng,
        "t-man",
        Some("back to work"),
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("in_progress"),
        }],
    );
    eng.execute(release_req("t-man", "w2", true)).unwrap();
    let chk = check_ready(&eng, "t-man");
    assert!(
        !chk.reasons.iter().any(|r| r.contains("durable claim")),
        "old durable claim must not resurrect after manual patch out of in_progress: {:?}",
        chk.reasons
    );
}

#[test]
fn orient_claim_rejects_blank_worker_and_trims_whitespace() {
    let (_tmp, _kb_dir, _cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-ori", "accepted");

    for bad in ["", "   "] {
        assert_eq!(
            eng.execute(orient_claim_req("t-ori", bad))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    let Outcome::Orient(out) = eng.execute(orient_claim_req("t-ori", "  w1  ")).unwrap() else {
        panic!("expected Orient");
    };
    assert_eq!(out.lease.as_ref().unwrap().worker_id, "w1");

    let rel = eng.execute(release_req("t-ori", "w1", false)).unwrap();
    assert!(matches!(rel, Outcome::Lease(ref l) if l.action == "released"));
}

#[test]
fn same_holder_reclaim_refuses_review_and_parked_and_rival_gets_suggestion() {
    let (_tmp, _kb_dir, _cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-linger", "accepted");
    eng.execute(claim_req("t-linger", "w1", false)).unwrap();

    // Rival gets LEASE_HELD with actionable suggestion
    let rival_err = eng.execute(claim_req("t-linger", "w2", false)).unwrap_err();
    assert_eq!(rival_err.code, ErrorCode::LeaseHeld);
    assert!(rival_err.suggestion().unwrap_or("").contains("--force"));

    // Move item to review via manual patch while WAL lease still lingers
    patch_ops(
        &eng,
        "t-linger",
        Some("manual move to review"),
        vec![PatchOp::Set {
            field: "status".into(),
            value: json!("review"),
        }],
    );
    assert_eq!(
        eng.execute(claim_req("t-linger", "w1", false))
            .unwrap_err()
            .code,
        ErrorCode::TransitionDenied
    );
    assert_eq!(
        eng.execute(claim_req("t-linger", "w1", true))
            .unwrap_err()
            .code,
        ErrorCode::TransitionDenied
    );
    assert_eq!(get_field(&eng, "t-linger", "status"), Some(json!("review")));

    // Move back to accepted and park while WAL lease still lingers -> ValidationFailed
    patch_ops(
        &eng,
        "t-linger",
        Some("reopen and park"),
        vec![
            PatchOp::Set {
                field: "status".into(),
                value: json!("accepted"),
            },
            PatchOp::Set {
                field: "parked_awaiting".into(),
                value: json!("ops"),
            },
        ],
    );
    assert_eq!(
        eng.execute(claim_req("t-linger", "w1", false))
            .unwrap_err()
            .code,
        ErrorCode::ValidationFailed
    );
}

#[test]
fn pull_next_durable_checks_write_cap_and_board_places_no_in_progress_schema() {
    let (_tmp, kb_dir, cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-1", "accepted");

    let restricted = Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .with_authorizer(Arc::new(ClaimOnlyAuthz));
    let err = restricted
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: Some("proj".into()),
            worker_id: Some("w1".into()),
            run_id: None,
            ttl_secs: Some(300),
            durable: true,
            ..QueuePullNextRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);

    // Schema without state_machine and without `in_progress` in status select options
    let tmp2 = TempDir::new().unwrap();
    let kb2 = tmp2.path().join("kb2");
    let cache2 = tmp2.path().join("cache2");
    std::fs::create_dir_all(&kb2).unwrap();
    let yaml = r#"version: 2
name: simple
types:
  card:
    default_path: "cards/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: owner
        dispatchable_states: [open]
        effective_in_progress_state: in_progress
        board:
          lanes:
            - { name: todo, states: [open] }
            - { name: doing, states: [in_progress], include_active_leases: true }
            - { name: done, states: [done] }
    fields:
      status: { type: select, options: [open, done], default: open, required: true }
      owner: { type: text }
"#;
    std::fs::write(kb2.join("kb.yaml"), yaml).unwrap();
    let e2 = Engine::new(&kb2).with_cache_dir(&cache2);
    e2.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "card".into(),
        id: Some("c-1".into()),
        title: "Card 1".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("status".into(), json!("open"))]),
        body: "Body.".into(),
        dry_run: false,
    }))
    .unwrap();
    e2.execute(claim_req("c-1", "w-card", true)).unwrap();

    // Wipe cache and verify board/ready/check-ready agree
    drop(e2);
    std::fs::remove_dir_all(&cache2).unwrap();
    let rebuilt = Engine::new(&kb2).with_cache_dir(&cache2);
    assert!(ready_ids(&rebuilt).is_empty());
    let chk = check_ready(&rebuilt, "c-1");
    assert!(!chk.ready);
    assert_eq!(chk.effective_status, "in_progress");

    let Outcome::QueueBoard(board) = rebuilt
        .execute(Request::QueueBoard(QueueBoardRequest::default()))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    let doing = board.lanes.get("doing").cloned().unwrap_or_default();
    assert_eq!(doing.len(), 1);
    assert_eq!(doing[0].id, "c-1");
    assert_eq!(doing[0].effective_status, "in_progress");
}

#[test]
fn heartbeat_post_cache_wipe_restores_durable_lease_and_guards_settled() {
    let (_tmp, kb_dir, cache_dir, eng) = init_sw_kb();
    create_task(&eng, "t-hb", "accepted");
    create_task(&eng, "t-done", "done");

    // Settled entry refuses heartbeat with TransitionDenied
    let settled_err = eng
        .execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-done".into(),
            worker_id: "w1".into(),
            ttl_secs: Some(300),
        }))
        .unwrap_err();
    assert_eq!(settled_err.code, ErrorCode::TransitionDenied);

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-hb".into(),
        worker_id: "w1".into(),
        run_id: Some("run-hb".into()),
        ttl_secs: Some(300),
        durable: true,
    }))
    .unwrap();

    drop(eng);
    std::fs::remove_dir_all(&cache_dir).unwrap();
    let rebuilt = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    // Rival heartbeat after cache wipe fails with LEASE_HELD + suggestion
    let rival_err = rebuilt
        .execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-hb".into(),
            worker_id: "w2".into(),
            ttl_secs: Some(300),
        }))
        .unwrap_err();
    assert_eq!(rival_err.code, ErrorCode::LeaseHeld);
    assert!(rival_err.suggestion().unwrap_or("").contains("--force"));

    // Owner heartbeat after cache wipe re-establishes WAL lease cleanly
    let Outcome::Lease(hb) = rebuilt
        .execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-hb".into(),
            worker_id: "w1".into(),
            ttl_secs: Some(600),
        }))
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert_eq!(hb.action, "heartbeat");
    let lease = hb.lease.as_ref().unwrap();
    assert_eq!(lease.worker_id, "w1");
    assert_eq!(lease.run_id.as_deref(), Some("run-hb"));
    assert!(check_ready(&rebuilt, "t-hb").active_lease.is_some());
}

#[test]
fn queue_claim_syncs_cross_kb_blocker_before_evaluating_gate() {
    let tmp = TempDir::new().unwrap();
    let lib_root = tmp.path().join("lib");
    let kb_a = lib_root.join("alpha");
    let kb_b = lib_root.join("beta");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_a).unwrap();
    std::fs::create_dir_all(&kb_b).unwrap();

    let init_kb = |dir: &Path, name: &str| {
        let e = Engine::new(dir).with_cache_dir(&cache_dir);
        e.execute(Request::Init(InitRequest {
            dir: dir.to_path_buf(),
            name: Some(name.into()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    };
    init_kb(&kb_a, "alpha");
    init_kb(&kb_b, "beta");
    std::fs::write(
        lib_root.join(".fes2-library.toml"),
        "library = \"cross\"\n[kbs]\nalpha = \"./alpha\"\nbeta = \"./beta\"\n",
    )
    .unwrap();

    let eng = Engine::new(&lib_root).with_cache_dir(&cache_dir);
    create_task_in(&eng, Some("beta"), "b-1", "accepted", BTreeMap::new());
    create_task_in(
        &eng,
        Some("alpha"),
        "a-1",
        "accepted",
        BTreeMap::from([("blocked_by".into(), json!(["beta:b-1"]))]),
    );

    let err = eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("alpha".into()),
            id: "a-1".into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::ValidationFailed);

    // Externally update beta/backlog/b-1.md on disk to done without running sync
    let b_md = kb_b.join("backlog").join("b-1.md");
    let raw = std::fs::read_to_string(&b_md).unwrap();
    std::fs::write(&b_md, raw.replace("status: accepted", "status: done")).unwrap();

    let ok = eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: Some("alpha".into()),
            id: "a-1".into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }))
        .unwrap();
    assert!(matches!(ok, Outcome::Lease(ref l) if l.action == "claimed"));
}
