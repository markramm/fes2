#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, DeleteRequest, EpistemicState, ErrorCode, InitRequest, InitTemplate,
    LintRequest, MetaAppendRequest, MetaKind, MetaListRequest, Outcome, PatchOp, PatchRequest,
    QueueCheckReadyRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueReviewRequest,
    QueueTransitionRequest, Request, ReviewVerdict,
};
#[cfg(unix)]
use fes2_model::{GetRequest, QueuePullNextRequest, QueueReadyRequest, QueueReleaseRequest};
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

fn create_backlog_req(id: &str, status: &str, title: &str, dry_run: bool) -> Request {
    Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!(status)),
        ]),
        body: "Body.".into(),
        dry_run,
    })
}

fn create_backlog(eng: &Engine, id: &str, status: &str) {
    eng.execute(create_backlog_req(id, status, &format!("Task {id}"), false))
        .unwrap();
}

fn transition_req(id: &str, to_status: &str, worker: &str, release_lease: bool) -> Request {
    Request::QueueTransition(QueueTransitionRequest {
        kb: None,
        id: id.into(),
        to_status: to_status.into(),
        worker_id: Some(worker.into()),
        reason: None,
        expect_hash: None,
        release_lease,
        force: false,
    })
}

#[cfg(unix)]
#[test]
fn durable_claim_rolls_back_md_patch_when_meta_append_fails() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "t-rb", "accepted");

    let md_path = kb_dir.join("backlog").join("t-rb.md");
    let orig_bytes = std::fs::read(&md_path).unwrap();
    let meta_dir = kb_dir.join(".kb").join("meta");
    std::fs::create_dir_all(&meta_dir).unwrap();
    std::fs::set_permissions(&meta_dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    // 1. queue claim --durable fails on meta append and atomically restores .md + index + WAL.
    let err = eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "t-rb".into(),
            worker_id: "w1".into(),
            run_id: Some("run-1".into()),
            ttl_secs: Some(300),
            durable: true,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(
        std::fs::read(&md_path).unwrap(),
        orig_bytes,
        "durable claim failure must restore original .md bytes"
    );

    // 2. queue pull-next --durable also rolls back cleanly.
    let err2 = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some("w2".into()),
            run_id: None,
            ttl_secs: Some(300),
            durable: true,
            ..QueuePullNextRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err2.code, ErrorCode::PermissionDenied);
    assert_eq!(std::fs::read(&md_path).unwrap(), orig_bytes);

    // Restore permissions before assertions/cleanup.
    std::fs::set_permissions(&meta_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    let Outcome::Entry(e) = eng
        .execute(Request::Get(GetRequest {
            id: "t-rb".into(),
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(e.fields.get("status"), Some(&json!("accepted")));
    assert_eq!(e.fields.get("assignee"), None);

    let Outcome::QueueReady(ready) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(ready.items.len(), 1);
    assert_eq!(ready.items[0].id, "t-rb");
    assert!(ready.items[0].lease.is_none());
}

#[test]
fn heartbeat_rejects_parked_item_after_cache_wipe() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "t-park", "accepted");

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-park".into(),
        worker_id: "w1".into(),
        run_id: Some("r1".into()),
        ttl_secs: Some(300),
        durable: true,
    }))
    .unwrap();
    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "t-park".into(),
        expect_hash: None,
        reason: None,
        ops: vec![PatchOp::Set {
            field: "parked_awaiting".into(),
            value: json!("ops-approval"),
        }],
        ..Default::default()
    }))
    .unwrap();
    drop(eng);
    std::fs::remove_dir_all(&cache_dir).unwrap();
    let rebuilt = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    let hb_err = rebuilt
        .execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-park".into(),
            worker_id: "w1".into(),
            ttl_secs: Some(300),
        }))
        .unwrap_err();
    assert_eq!(hb_err.code, ErrorCode::ValidationFailed);
    let Outcome::QueueCheckReady(chk) = rebuilt
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: "t-park".into(),
        }))
        .unwrap()
    else {
        panic!("expected QueueCheckReady");
    };
    assert!(
        chk.active_lease.is_none(),
        "heartbeat must not resurrect WAL lease on parked item"
    );
}

#[test]
fn keep_lease_transition_stays_consistent_for_wal_and_durable_claims() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "t-eph", "accepted");
    create_backlog(&eng, "t-dur", "accepted");

    // 1. Ephemeral claim -> accepted -> in_progress --keep-lease succeeds and retains lease.
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-eph".into(),
        worker_id: "w1".into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: false,
    }))
    .unwrap();
    let Outcome::Lease(tr_ok) = eng
        .execute(transition_req("t-eph", "in_progress", "w1", false))
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert!(tr_ok.lease.is_some());

    // 2. Active WAL lease -> settled status with --keep-lease is refused.
    let settled_err = eng
        .execute(transition_req("t-eph", "done", "w1", false))
        .unwrap_err();
    assert_eq!(settled_err.code, ErrorCode::InvalidArgument);

    // 3. Durable claim -> leaving in_progress (review or done) with --keep-lease is refused.
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-dur".into(),
        worker_id: "w1".into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: true,
    }))
    .unwrap();
    for bad_target in ["review", "done"] {
        let err = eng
            .execute(transition_req("t-dur", bad_target, "w1", false))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument, "target={bad_target}");
    }
    let Outcome::Lease(tr_rel) = eng
        .execute(transition_req("t-dur", "review", "w1", true))
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert!(tr_rel.lease.is_none());
}

#[test]
fn review_changes_requested_matches_transitions_case_insensitively() {
    let tmp = TempDir::new().unwrap();
    for (idx, transitions_yaml, expected_to) in [
        (
            1,
            "        - { from: Review, to: [In_Progress, Done] }\n",
            "In_Progress",
        ),
        (
            2,
            "        - { from: Review, to: [Accepted, Done] }\n",
            "Accepted",
        ),
    ] {
        let kb_dir = tmp.path().join(format!("kb-{idx}"));
        let cache_dir = tmp.path().join(format!("cache-{idx}"));
        std::fs::create_dir_all(&kb_dir).unwrap();
        let yaml = format!(
            r#"version: 2
name: review_ci_{idx}
types:
  task:
    default_path: "tasks/{{id}}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [Accepted]
        effective_in_progress_state: In_Progress
        review_state: Review
        approved_state: Done
    state_machine:
      field: status
      initial: Accepted
      settled: [Done]
      states: [Accepted, In_Progress, Review, Done]
      transitions:
        - {{ from: Accepted, to: [In_Progress, Review] }}
        - {{ from: In_Progress, to: [Review] }}
{transitions_yaml}    fields:
      status: {{ type: select, options: [Accepted, In_Progress, Review, Done], default: Accepted, required: true }}
"#
        );
        std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
        let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "task".into(),
            id: Some("t-rev".into()),
            title: "Review Target".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("status".into(), json!("Review"))]),
            body: "Body.".into(),
            dry_run: false,
        }))
        .unwrap();
        let Outcome::QueueReview(rev) = eng
            .execute(Request::QueueReview(QueueReviewRequest {
                kb: None,
                id: "t-rev".into(),
                verdict: ReviewVerdict::ChangesRequested,
                reviewer: Some("rev-1".into()),
                reason: Some("Needs fixes".into()),
                expect_hash: None,
                force: false,
            }))
            .unwrap()
        else {
            panic!("expected QueueReview");
        };
        assert_eq!(rev.to_status, expected_to);
    }
}

#[test]
fn delete_then_recreate_same_id_archives_tombstoned_meta_and_starts_clean() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "foo-1", "accepted");

    // Challenge entry so it becomes Contested with 1 open challenge.
    let Outcome::Meta(m1) = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "foo-1".into(),
            kind: MetaKind::Challenge,
            target: "entry".into(),
            quote: None,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "Old unresolved challenge".into(),
            author: "auditor".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(m1.epistemic.state, EpistemicState::Contested);
    assert_eq!(m1.epistemic.open_challenges, 1);

    // Default delete retains tombstoned .kb/meta/foo-1.jsonl.
    eng.execute(Request::Delete(DeleteRequest {
        kb: None,
        id: "foo-1".into(),
        expect_hash: None,
        purge_meta: false,
        dry_run: false,
        force: true,
    }))
    .unwrap();
    let live_meta = kb_dir.join(".kb").join("meta").join("foo-1.jsonl");
    assert!(live_meta.is_file());

    // Dry-run create must NOT archive or disturb the tombstoned ledger.
    eng.execute(create_backlog_req("foo-1", "accepted", "Dry Run", true))
        .unwrap();
    assert!(live_meta.is_file());

    // Real create archives the old tombstoned ledger and starts brand-new entry clean.
    let Outcome::Write(created) = eng
        .execute(create_backlog_req("foo-1", "accepted", "Brand New", false))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert_eq!(created.epistemic_state, EpistemicState::Unverified);
    assert!(!live_meta.exists());

    let Outcome::Meta(m2) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "foo-1".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert!(
        m2.records.is_empty(),
        "expected 0 active records: {:?}",
        m2.records
    );
    assert_eq!(m2.epistemic.state, EpistemicState::Unverified);
    assert_eq!(m2.epistemic.open_challenges, 0);

    // Archived audit trail preserves both the prior challenge and the delete tombstone.
    let archive_dir = kb_dir.join(".kb").join("meta").join(".archive");
    let archived: Vec<_> = std::fs::read_dir(&archive_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(archived.len(), 1, "expected 1 archived file: {archived:?}");
    let archived_text = std::fs::read_to_string(&archived[0]).unwrap();
    assert!(archived_text.contains("Old unresolved challenge"));
    assert!(archived_text.contains("\"tombstone\":true"));

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default())).unwrap() else {
        panic!("expected Lint");
    };
    assert_eq!(lint.error_count, 0, "findings: {:?}", lint.findings);
}

#[cfg(unix)]
#[test]
fn durable_release_rolls_back_md_patch_when_meta_append_fails() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "t-rel", "accepted");
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-rel".into(),
        worker_id: "w1".into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: true,
    }))
    .unwrap();

    let md_path = kb_dir.join("backlog").join("t-rel.md");
    let claimed_bytes = std::fs::read(&md_path).unwrap();
    let ledger = kb_dir.join(".kb").join("meta").join("t-rel.jsonl");
    std::fs::set_permissions(&ledger, std::fs::Permissions::from_mode(0o444)).unwrap();

    let err = eng
        .execute(Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: "t-rel".into(),
            worker_id: Some("w1".into()),
            force: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
    assert_eq!(std::fs::read(&md_path).unwrap(), claimed_bytes);
}
