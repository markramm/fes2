#![allow(clippy::unwrap_used, clippy::expect_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, Outcome, PatchOp, PatchRequest, QueueBoardRequest,
    QueueCheckReadyRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueParkRequest,
    QueuePullNextRequest, QueueReadyRequest, QueueReleaseRequest, QueueReviewRequest,
    QueueSubmitRequest, Request, ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

fn write_wt_kb(dir: &Path) {
    let yaml = r#"version: 2
name: wt_edge
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        write_through: true
        claimed_state: in_progress
        release_state: open
        dispatchable_states: [open]
        review_state: review
        approved_state: done
        exclude_if_present: [human_step]
        board:
          lanes:
            - { name: Ready, states: [open] }
            - { name: Active, states: [in_progress], include_active_leases: true }
            - { name: Review, states: [review] }
            - { name: Done, states: [done] }
    state_machine:
      field: status
      initial: open
      settled: [done]
      states: [open, in_progress, review, done]
    fields:
      status: { type: select, options: [open, in_progress, review, done], default: open }
      assignee: { type: text }
      parked_awaiting: { type: text }
      retest_after: { type: date }
      human_step: { type: text }
"#;
    std::fs::write(dir.join("kb.yaml"), yaml).unwrap();
}

fn create_task(engine: &Engine, id: &str, status: &str) {
    let mut fields = BTreeMap::new();
    fields.insert("status".to_owned(), json!(status));
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "task".to_owned(),
            id: Some(id.to_owned()),
            title: format!("Task {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Task body.\n".to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

fn claim_task(
    engine: &Engine,
    id: &str,
    worker: &str,
    durable: bool,
) -> Result<Outcome, fes2_model::FesError> {
    engine.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.to_owned(),
        worker_id: worker.to_owned(),
        run_id: None,
        ttl_secs: Some(3600),
        durable,
    }))
}

fn release_task(engine: &Engine, id: &str, worker: &str, force: bool) {
    engine
        .execute(Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: id.to_owned(),
            worker_id: Some(worker.to_owned()),
            force,
        }))
        .unwrap();
}

fn heartbeat_task(
    engine: &Engine,
    id: &str,
    worker: &str,
) -> Result<Outcome, fes2_model::FesError> {
    engine.execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
        kb: None,
        id: id.to_owned(),
        worker_id: worker.to_owned(),
        ttl_secs: Some(3600),
    }))
}

fn get_fields(engine: &Engine, id: &str) -> BTreeMap<String, serde_json::Value> {
    let out = engine
        .execute(Request::Get(GetRequest {
            kb: None,
            id: id.to_owned(),
            ..GetRequest::default()
        }))
        .unwrap();
    if let Outcome::Entry(e) = out {
        e.fields
    } else {
        BTreeMap::new()
    }
}

fn backdate_durable_claim_meta(kb_dir: &Path, id: &str) {
    let meta_path = kb_dir.join(".kb").join("meta").join(format!("{id}.jsonl"));
    let raw = std::fs::read_to_string(&meta_path).unwrap();
    let updated: Vec<String> = raw
        .lines()
        .map(|line| {
            let mut v: serde_json::Value = serde_json::from_str(line).unwrap();
            if let Some(dc) = v.get_mut("data").and_then(|d| d.get_mut("durable_claim")) {
                if dc.get("expires_at").is_some() {
                    dc["expires_at"] = json!("2020-01-01T00:00:00.000Z");
                }
            }
            serde_json::to_string(&v).unwrap()
        })
        .collect();
    std::fs::write(&meta_path, format!("{}\n", updated.join("\n"))).unwrap();
}

#[test]
fn cross_cache_release_and_reclaim_evict_stale_local_wal_leases() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    write_wt_kb(&kb_dir);

    let eng_a = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-a"));
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-b"));
    for id in ["t-1", "t-2", "t-3"] {
        create_task(&eng_a, id, "open");
    }

    // 1) Cache A claims t-1, then Cache B releases it externally.
    claim_task(&eng_a, "t-1", "worker-a", false).unwrap();
    release_task(&eng_b, "t-1", "worker-b", true);

    // Cache A still has its stale local WAL lease, yet ready/check-ready/board trust disk.
    let ready = eng_a
        .execute(Request::QueueReady(QueueReadyRequest::default()))
        .unwrap();
    assert!(matches!(ready, Outcome::QueueReady(ref r) if r.items.iter().any(|i| i.id == "t-1")));
    let cr = eng_a
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: "t-1".to_owned(),
        }))
        .unwrap();
    assert!(matches!(cr, Outcome::QueueCheckReady(ref c) if c.ready && c.active_lease.is_none()));
    let board = eng_a
        .execute(Request::QueueBoard(QueueBoardRequest::default()))
        .unwrap();
    assert!(matches!(
        board,
        Outcome::QueueBoard(ref b)
            if b.lanes["Ready"].iter().any(|i| i.id == "t-1")
                && !b.active_leases.iter().any(|l| l.id == "t-1")
    ));

    // Stale-cache heartbeat MUST fail with LeaseHeld and evict the stale WAL lease.
    let hb_err = heartbeat_task(&eng_a, "t-1", "worker-a").unwrap_err();
    assert_eq!(hb_err.code, ErrorCode::LeaseHeld);
    // Another worker in Cache A can immediately claim t-1 without hitting stale LeaseHeld.
    claim_task(&eng_a, "t-1", "worker-b", false).unwrap();

    // 2) Cache A claims t-2, Cache B force-releases & claims for worker-b.
    claim_task(&eng_a, "t-2", "worker-a", false).unwrap();
    release_task(&eng_b, "t-2", "worker-b", true);
    claim_task(&eng_b, "t-2", "worker-b", false).unwrap();
    let hb2 = heartbeat_task(&eng_a, "t-2", "worker-a").unwrap_err();
    assert_eq!(hb2.code, ErrorCode::LeaseHeld);
    assert!(hb2.message.contains("worker-b"), "got: {}", hb2.message);

    // 3) Cache A claims t-3, Cache B releases & adds exclusion (`human_step`).
    //    worker-a re-claiming in Cache A must NOT take the renewal fast path bypassing exclusions.
    claim_task(&eng_a, "t-3", "worker-a", false).unwrap();
    release_task(&eng_b, "t-3", "worker-b", true);
    eng_b
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "t-3".to_owned(),
            ops: vec![PatchOp::Set {
                field: "human_step".to_owned(),
                value: json!("needs signoff"),
            }],
            ..PatchRequest::default()
        }))
        .unwrap();
    let err_excl = claim_task(&eng_a, "t-3", "worker-a", false).unwrap_err();
    assert_eq!(err_excl.code, ErrorCode::ValidationFailed);
    assert!(err_excl.message.contains("human_step"));
}

fn write_review_park_kb(dir: &Path) {
    let yaml = r#"version: 2
name: review_park
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        write_through: true
        claimed_state: In_Progress
        release_state: Accepted
        dispatchable_states: [Accepted]
        allow_reclaim_in_progress: true
        review_state: Review
        approved_state: Done
    state_machine:
      field: status
      initial: Accepted
      settled: [Done]
      states: [Accepted, In_Progress, Review, Done]
      transitions:
        - { from: Accepted, to: [In_Progress, Review, Done] }
        - { from: In_Progress, to: [Accepted, Review, Done] }
        - { from: Review, to: [In_Progress, Done] }
    fields:
      status: { type: select, options: [Accepted, In_Progress, Review, Done], default: Accepted }
      assignee: { type: text }
      parked_awaiting: { type: text }
      retest_after: { type: date }
"#;
    std::fs::write(dir.join("kb.yaml"), yaml).unwrap();
}

#[test]
fn review_request_changes_clears_stale_assignee() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    write_review_park_kb(&kb_dir);

    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-a"));
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-b"));
    create_task(&eng, "t-rev", "Accepted");

    claim_task(&eng, "t-rev", "worker-a", false).unwrap();
    eng.execute(Request::QueueSubmit(QueueSubmitRequest {
        kb: None,
        id: "t-rev".to_owned(),
        worker_id: Some("worker-a".to_owned()),
        note: Some("ready for review".to_owned()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();
    eng_b
        .execute(Request::QueueReview(QueueReviewRequest {
            kb: None,
            id: "t-rev".to_owned(),
            verdict: ReviewVerdict::ChangesRequested,
            reviewer: Some("reviewer-1".to_owned()),
            reason: Some("needs tweak".to_owned()),
            expect_hash: None,
            force: false,
        }))
        .unwrap();
    let rev_fields = get_fields(&eng_b, "t-rev");
    assert_eq!(
        rev_fields.get("status").and_then(|v| v.as_str()),
        Some("In_Progress")
    );
    assert!(!rev_fields.contains_key("assignee"));
    claim_task(&eng_b, "t-rev", "worker-b", false).unwrap();
}

#[test]
fn expired_park_clears_stale_assignee_and_restores_release_state() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    write_review_park_kb(&kb_dir);

    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-a"));
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-b"));
    create_task(&eng, "t-park", "Accepted");

    claim_task(&eng, "t-park", "worker-a", false).unwrap();
    backdate_durable_claim_meta(&kb_dir, "t-park");

    eng_b
        .execute(Request::QueuePark(QueueParkRequest {
            kb: None,
            id: "t-park".to_owned(),
            worker_id: Some("worker-b".to_owned()),
            awaiting: "upstream fix".to_owned(),
            retest_after: None,
            expect_hash: None,
            force: false,
        }))
        .unwrap();
    let parked_fields = get_fields(&eng_b, "t-park");
    assert_eq!(
        parked_fields.get("status").and_then(|v| v.as_str()),
        Some("Accepted")
    );
    assert!(!parked_fields.contains_key("assignee"));
    assert_eq!(
        parked_fields
            .get("parked_awaiting")
            .and_then(|v| v.as_str()),
        Some("upstream fix")
    );
    eng_b
        .execute(Request::Patch(PatchRequest {
            kb: None,
            id: "t-park".to_owned(),
            ops: vec![PatchOp::Unset {
                field: "parked_awaiting".to_owned(),
            }],
            ..PatchRequest::default()
        }))
        .unwrap();
    claim_task(&eng_b, "t-park", "worker-b", false).unwrap();
}

#[test]
fn expired_durable_claim_agrees_across_ready_check_ready_and_pull_next() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: dur_parity
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        dispatchable_states: [open]
    state_machine:
      field: status
      initial: open
      settled: [done]
      states: [open, in_progress, done]
    fields:
      status: { type: select, options: [open, in_progress, done], default: open }
      assignee: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();

    let eng_a = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-a"));
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-b"));
    create_task(&eng_a, "t-dur", "open");

    claim_task(&eng_a, "t-dur", "worker-a", true).unwrap();
    backdate_durable_claim_meta(&kb_dir, "t-dur");

    let ready = eng_b
        .execute(Request::QueueReady(QueueReadyRequest::default()))
        .unwrap();
    assert!(
        matches!(ready, Outcome::QueueReady(ref r) if r.items.len() == 1 && r.items[0].id == "t-dur")
    );
    let cr = eng_b
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: "t-dur".to_owned(),
        }))
        .unwrap();
    assert!(matches!(cr, Outcome::QueueCheckReady(ref c) if c.ready));
    let pulled = eng_b
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some("worker-b".to_owned()),
            durable: true,
            ..QueuePullNextRequest::default()
        }))
        .unwrap();
    assert!(
        matches!(pulled, Outcome::QueuePullNext(ref p) if p.claimed && p.item.as_ref().is_some_and(|i| i.id == "t-dur"))
    );
}

#[test]
fn capitalized_state_machine_without_transitions_and_explicit_assignee_slot() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: cap_states
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: handler
        write_through: true
        claimed_state: in_progress
        release_state: accepted
        dispatchable_states: [Accepted]
        exclude_assignees: [alice]
    state_machine:
      field: status
      initial: Accepted
      settled: [Done]
      states: [Accepted, In_Progress, Done]
    fields:
      status: { type: select, options: [Accepted, In_Progress, Done], default: Accepted }
      handler: { type: text }
      owner: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();

    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    for (id, owner, handler) in [
        ("t-owner-alice", Some("alice"), None),
        ("t-handler-alice", None, Some("alice")),
    ] {
        let mut fields = BTreeMap::new();
        fields.insert("status".to_owned(), json!("Accepted"));
        if let Some(o) = owner {
            fields.insert("owner".to_owned(), json!(o));
        }
        if let Some(h) = handler {
            fields.insert("handler".to_owned(), json!(h));
        }
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "task".to_owned(),
            id: Some(id.to_owned()),
            title: format!("Task {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Body.\n".to_owned(),
            dry_run: false,
        }))
        .unwrap();
    }

    // Explicit `assignee: handler` must NOT fall back to `owner: alice`.
    let ready = eng
        .execute(Request::QueueReady(QueueReadyRequest::default()))
        .unwrap();
    if let Outcome::QueueReady(r) = ready {
        let ids: Vec<&str> = r.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["t-owner-alice"]);
    } else {
        assert_eq!("unexpected", "QueueReady");
    }

    // Claim writes canonical "In_Progress"; release restores canonical "Accepted".
    claim_task(&eng, "t-owner-alice", "bot-1", false).unwrap();
    let after_claim = get_fields(&eng, "t-owner-alice");
    assert_eq!(
        after_claim.get("status").and_then(|v| v.as_str()),
        Some("In_Progress")
    );
    assert_eq!(
        after_claim.get("handler").and_then(|v| v.as_str()),
        Some("bot-1")
    );

    release_task(&eng, "t-owner-alice", "bot-1", false);
    let after_release = get_fields(&eng, "t-owner-alice");
    assert_eq!(
        after_release.get("status").and_then(|v| v.as_str()),
        Some("Accepted")
    );
    assert!(!after_release.contains_key("handler"));
}
