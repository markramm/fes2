#![allow(clippy::unwrap_used)]

use chrono::Utc;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, OrientRequest, Outcome, QueueCheckReadyRequest,
    QueueClaimRequest, QueueHeartbeatRequest, QueuePullNextRequest, QueueReadyRequest,
    QueueReleaseRequest, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tempfile::TempDir;

const WRITE_THROUGH_KB_YAML: &str = r#"version: 2
name: cutover_wt
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        priority: priority
        rank: rank
        dispatchable_states: [open]
        claimed_state: in_progress
        release_state: open
        write_through: true
        default_ttl_secs: 5400
        allow_reclaim_in_progress: true
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, in_progress, review, done, closed]
      transitions:
        - { from: open, to: [in_progress, done, closed] }
        - { from: in_progress, to: [open, review, done] }
        - { from: review, to: [open, in_progress, done] }
    fields:
      status: { type: select, options: [open, in_progress, review, done, closed], default: open, required: true }
      priority: { type: select, options: [critical, high, medium, low], default: medium }
      rank: { type: number }
      assignee: { type: text }
      custom_note: { type: text }
"#;

const CLAIMABLE_STATES_KB_YAML: &str = r#"version: 2
name: cutover_states
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        dispatchable_states: [open]
        claimable_states: [open, in_progress]
        claimed_state: in_progress
        release_state: open
        write_through: true
    fields:
      status: { type: select, options: [open, in_progress, done], default: open, required: true }
      assignee: { type: text }
"#;

fn setup_kb(yaml: &str) -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(kb_dir.join("tasks")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    (tmp, kb_dir)
}

fn seed_task(eng: &Engine, id: &str, status: &str, extra: &[(&str, serde_json::Value)]) {
    let mut fields = BTreeMap::from([("status".to_owned(), json!(status))]);
    for (k, v) in extra {
        fields.insert((*k).to_owned(), v.clone());
    }
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "task".into(),
        id: Some(id.into()),
        title: format!("Task {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: format!("Body for {id}."),
        dry_run: false,
    }))
    .unwrap();
}

fn get_entry_fields(eng: &Engine, id: &str) -> BTreeMap<String, serde_json::Value> {
    let out = eng
        .execute(Request::Get(GetRequest {
            id: id.into(),
            ..Default::default()
        }))
        .unwrap();
    if let Outcome::Entry(e) = out {
        Some(e.fields)
    } else {
        None
    }
    .unwrap()
}

fn ready_ids(eng: &Engine) -> Vec<String> {
    let out = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 50,
            ..QueueReadyRequest::default()
        }))
        .unwrap();
    let r = if let Outcome::QueueReady(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    r.items.into_iter().map(|i| i.id).collect()
}

fn unwrap_lease(out: Outcome) -> fes2_model::LeaseOutcome {
    if let Outcome::Lease(l) = out {
        Some(l)
    } else {
        None
    }
    .unwrap()
}

fn claim_wt(id: &str, worker: &str, run_id: Option<&str>) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: run_id.map(str::to_owned),
        ttl_secs: None,
        durable: false,
    })
}

#[test]
fn write_through_claim_without_durable_flag_and_cross_cache_dir_mutex_race() {
    let (tmp, kb_dir) = setup_kb(WRITE_THROUGH_KB_YAML);
    let cache_a = tmp.path().join("cache-a");
    let cache_b = tmp.path().join("cache-b");

    let eng_a = Engine::new(&kb_dir).with_cache_dir(&cache_a);
    let eng_b = Engine::new(&kb_dir).with_cache_dir(&cache_b);
    seed_task(
        &eng_a,
        "t-race",
        "open",
        &[("custom_note", json!("keep-verbatim"))],
    );

    let barrier = Arc::new(Barrier::new(2));
    let (res_a, res_b) = std::thread::scope(|s| {
        let (b1, kb1, c1) = (Arc::clone(&barrier), kb_dir.clone(), cache_a.clone());
        let h1 = s.spawn(move || {
            let e = Engine::new(&kb1).with_cache_dir(&c1);
            b1.wait();
            e.execute(claim_wt("t-race", "worker-alpha", Some("run-a")))
        });
        let (b2, kb2, c2) = (Arc::clone(&barrier), kb_dir.clone(), cache_b.clone());
        let h2 = s.spawn(move || {
            let e = Engine::new(&kb2).with_cache_dir(&c2);
            b2.wait();
            e.execute(claim_wt("t-race", "worker-beta", Some("run-b")))
        });
        (h1.join().unwrap(), h2.join().unwrap())
    });

    assert_ne!(
        res_a.is_ok(),
        res_b.is_ok(),
        "exactly one race claimant must win"
    );
    let (winner, winner_eng, loser_err) = match (res_a, res_b) {
        (Ok(out), Err(err)) => (unwrap_lease(out).lease.unwrap().worker_id, &eng_a, err),
        (Err(err), Ok(out)) => (unwrap_lease(out).lease.unwrap().worker_id, &eng_b, err),
        (Ok(_), Ok(_)) | (Err(_), Err(_)) => unreachable!("assert_ne ensures one Ok and one Err"),
    };
    assert_eq!(loser_err.code, ErrorCode::LeaseHeld);
    assert!(loser_err.message.contains(&winner), "{}", loser_err.message);

    let fields = get_entry_fields(winner_eng, "t-race");
    assert_eq!(fields.get("status"), Some(&json!("in_progress")));
    assert_eq!(fields.get("assignee"), Some(&json!(winner)));
    assert_eq!(fields.get("custom_note"), Some(&json!("keep-verbatim")));

    let eng_c = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-c"));
    let rival_rel = eng_c
        .execute(Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: "t-race".into(),
            worker_id: Some("intruder".into()),
            force: false,
        }))
        .unwrap_err();
    assert_eq!(rival_rel.code, ErrorCode::LeaseHeld);

    let rel = unwrap_lease(
        eng_c
            .execute(Request::QueueRelease(QueueReleaseRequest {
                kb: None,
                id: "t-race".into(),
                worker_id: Some(winner),
                force: false,
            }))
            .unwrap(),
    );
    assert_eq!(rel.action, "released");
    let after_rel = get_entry_fields(&eng_c, "t-race");
    assert_eq!(after_rel.get("status"), Some(&json!("open")));
    assert_eq!(after_rel.get("assignee"), None);

    let reclaimed = unwrap_lease(
        eng_c
            .execute(claim_wt("t-race", "worker-gamma", None))
            .unwrap(),
    );
    assert_eq!(reclaimed.action, "claimed");
    assert_eq!(
        get_entry_fields(&eng_c, "t-race").get("assignee"),
        Some(&json!("worker-gamma"))
    );
}

#[test]
fn per_kb_default_ttl_applies_when_omitted_and_explicit_ttl_overrides() {
    let (tmp, kb_dir) = setup_kb(WRITE_THROUGH_KB_YAML);
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    for id in ["t-def", "t-exp", "t-pull", "t-ori"] {
        seed_task(&eng, id, "open", &[]);
    }

    let before = Utc::now();
    let c_def = unwrap_lease(
        eng.execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "t-def".into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: None,
            durable: false,
        }))
        .unwrap(),
    );
    let dur_def = (c_def.lease.unwrap().expires_at - before).num_seconds();
    assert!((5390..=5415).contains(&dur_def), "got {dur_def}s");

    let before_exp = Utc::now();
    let c_exp = unwrap_lease(
        eng.execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "t-exp".into(),
            worker_id: "w1".into(),
            run_id: None,
            ttl_secs: Some(1800),
            durable: false,
        }))
        .unwrap(),
    );
    let dur_exp = (c_exp.lease.unwrap().expires_at - before_exp).num_seconds();
    assert!((1790..=1815).contains(&dur_exp), "got {dur_exp}s");

    let before_hb = Utc::now();
    let hb = unwrap_lease(
        eng.execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-exp".into(),
            worker_id: "w1".into(),
            ttl_secs: None,
        }))
        .unwrap(),
    );
    let dur_hb = (hb.lease.unwrap().expires_at - before_hb).num_seconds();
    assert!((5390..=5415).contains(&dur_hb), "got {dur_hb}s");

    let before_ori = Utc::now();
    let ori_out = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("t-ori".into()),
            claim_worker: Some("w-ori".into()),
            claim_ttl_secs: None,
            claim_durable: false,
            ..OrientRequest::default()
        }))
        .unwrap();
    let ori = if let Outcome::Orient(v) = ori_out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    let dur_ori = (ori.lease.unwrap().expires_at - before_ori).num_seconds();
    assert!((5390..=5415).contains(&dur_ori), "got {dur_ori}s");
    assert_eq!(
        get_entry_fields(&eng, "t-ori").get("assignee"),
        Some(&json!("w-ori"))
    );

    let before_pull = Utc::now();
    let pull_out = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            worker_id: Some("w-pull".into()),
            ttl_secs: None,
            durable: false,
            ..QueuePullNextRequest::default()
        }))
        .unwrap();
    let pulled = if let Outcome::QueuePullNext(v) = pull_out {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert!(pulled.claimed);
    assert_eq!(pulled.item.as_ref().unwrap().id, "t-pull");
    assert_eq!(pulled.item.as_ref().unwrap().disk_status, "in_progress");
    let dur_pull = (pulled.lease.unwrap().expires_at - before_pull).num_seconds();
    assert!((5390..=5415).contains(&dur_pull), "got {dur_pull}s");
}

#[test]
fn v1_in_progress_reclaim_allows_empty_assignee_and_refuses_active_assignee() {
    for yaml in [WRITE_THROUGH_KB_YAML, CLAIMABLE_STATES_KB_YAML] {
        let (tmp, kb_dir) = setup_kb(yaml);
        let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

        seed_task(&eng, "v1-orphan", "in_progress", &[]);
        seed_task(
            &eng,
            "v1-held",
            "in_progress",
            &[("assignee", json!("legacy-worker"))],
        );

        assert_eq!(ready_ids(&eng), vec!["v1-orphan"]);

        let chk_out = eng
            .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
                kb: None,
                id: "v1-held".into(),
            }))
            .unwrap();
        let chk_held = if let Outcome::QueueCheckReady(v) = chk_out {
            Some(v)
        } else {
            None
        }
        .unwrap();
        assert!(!chk_held.ready);
        assert!(chk_held.reasons.iter().any(|r| r.contains("legacy-worker")));

        let err = eng
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: "v1-held".into(),
                worker_id: "new-worker".into(),
                run_id: None,
                ttl_secs: Some(300),
                durable: false,
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::LeaseHeld);
        assert!(err.message.contains("legacy-worker"));

        let claimed = unwrap_lease(
            eng.execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: "v1-orphan".into(),
                worker_id: "new-worker".into(),
                run_id: None,
                ttl_secs: Some(300),
                durable: false,
            }))
            .unwrap(),
        );
        assert_eq!(claimed.action, "claimed");
        let fields = get_entry_fields(&eng, "v1-orphan");
        assert_eq!(fields.get("status"), Some(&json!("in_progress")));
        assert_eq!(fields.get("assignee"), Some(&json!("new-worker")));
    }
}

#[test]
fn expired_write_through_claim_reclaimable_across_cache_dirs_and_heartbeat_extends() {
    let (tmp, kb_dir) = setup_kb(WRITE_THROUGH_KB_YAML);
    let eng_a = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-a"));
    let eng_b = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache-b"));
    seed_task(&eng_a, "t-expire", "open", &[]);
    seed_task(&eng_a, "t-keepalive", "open", &[]);

    // Only `t-expire` may run out. A short lease on `t-keepalive` could end before its heartbeat on
    // a slow machine, so the renewed expiry is read from disk instead.
    for (id, ttl_secs) in [("t-expire", 1), ("t-keepalive", 60)] {
        eng_a
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: id.into(),
                worker_id: "w-a".into(),
                run_id: None,
                ttl_secs: Some(ttl_secs),
                durable: false,
            }))
            .unwrap();
    }
    eng_a
        .execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "t-keepalive".into(),
            worker_id: "w-a".into(),
            ttl_secs: Some(600),
        }))
        .unwrap();
    let ledger = std::fs::read_to_string(kb_dir.join(".kb/meta/t-keepalive.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(ledger.lines().last().unwrap()).unwrap();
    let renewed_until: chrono::DateTime<Utc> = last["data"]["durable_claim"]["expires_at"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        renewed_until > Utc::now() + chrono::Duration::seconds(300),
        "{last}"
    );

    std::thread::sleep(Duration::from_millis(1200));

    assert_eq!(ready_ids(&eng_b), vec!["t-expire"]);

    let held = eng_b
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "t-keepalive".into(),
            worker_id: "w-b".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }))
        .unwrap_err();
    assert_eq!(held.code, ErrorCode::LeaseHeld);
    assert!(held.message.contains("w-a"));

    let reclaimed = unwrap_lease(
        eng_b
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: "t-expire".into(),
                worker_id: "w-b".into(),
                run_id: None,
                ttl_secs: Some(300),
                durable: false,
            }))
            .unwrap(),
    );
    assert_eq!(reclaimed.action, "claimed");
    assert_eq!(
        get_entry_fields(&eng_b, "t-expire").get("assignee"),
        Some(&json!("w-b"))
    );
}
