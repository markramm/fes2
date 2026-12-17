#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, MetaKind, MetaListRequest,
    OrientRequest, Outcome, QueueBoardRequest, QueueCheckReadyRequest, QueueClaimRequest,
    QueuePullNextRequest, QueuePulseRequest, QueueReadyRequest, QueueReleaseRequest, Request,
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

fn create_backlog(eng: &Engine, id: &str) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".to_owned(),
        id: Some(id.to_owned()),
        title: format!("Task {id}"),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
        ]),
        body: "Body.".to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

#[test]
fn canonical_kb_root_lease_contention_shared_across_two_distinct_libraries() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let shared_cache = root.join("shared-cache");
    let shared_kb = root.join("shared-kb");
    let other_kb = root.join("other-kb");

    let eng_a = init_sw_kb(&shared_kb, &shared_cache, "proj");
    let eng_c = init_sw_kb(&other_kb, &shared_cache, "other");
    create_backlog(&eng_a, "shared-task");

    // Library B uses a different library name AND KB alias (`work_alias`) pointing to the same canonical root
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"workspace-b\"\n\n[kbs]\nwork_alias = \"shared-kb\"\n",
    )
    .unwrap();
    let eng_b = Engine::new(root).with_cache_dir(&shared_cache);

    eng_a
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "shared-task".into(),
            worker_id: "worker-a".into(),
            run_id: None,
            ttl_secs: 600,
            durable: false,
        }))
        .unwrap();

    let Outcome::QueueReady(b_ready) = eng_b
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(b_ready.total_ready, 0);

    let Outcome::QueueBoard(b_board) = eng_b
        .execute(Request::QueueBoard(QueueBoardRequest { kb: None }))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    assert_eq!(b_board.active_leases.len(), 1);
    assert_eq!(b_board.active_leases[0].kb, "work_alias");
    assert_eq!(b_board.active_leases[0].worker_id, "worker-a");

    for req in [
        Request::QueueClaim(QueueClaimRequest {
            kb: Some("work_alias".into()),
            id: "shared-task".into(),
            worker_id: "worker-b".into(),
            run_id: None,
            ttl_secs: 600,
            durable: false,
        }),
        Request::Orient(OrientRequest {
            kb: Some("work_alias".into()),
            profile: Some("shared-task".into()),
            claim_worker: Some("worker-b".into()),
            ..OrientRequest::default()
        }),
        Request::QueueRelease(QueueReleaseRequest {
            kb: Some("work_alias".into()),
            id: "shared-task".into(),
            worker_id: Some("worker-b".into()),
            force: false,
        }),
    ] {
        assert_eq!(eng_b.execute(req).unwrap_err().code, ErrorCode::LeaseHeld);
    }

    // Unrelated KB C in the same shared cache never sees Library A's lease
    let Outcome::QueuePulse(c_pulse) = eng_c
        .execute(Request::QueuePulse(QueuePulseRequest {
            kb: None,
            since: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueuePulse");
    };
    assert!(c_pulse.active_leases.is_empty());

    // Worker A releasing via Library B unlocks Library A immediately
    eng_b
        .execute(Request::QueueRelease(QueueReleaseRequest {
            kb: Some("work_alias".into()),
            id: "shared-task".into(),
            worker_id: Some("worker-a".into()),
            force: false,
        }))
        .unwrap();
    let Outcome::QueueReady(a_ready) = eng_a
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(a_ready.total_ready, 1);
}

#[test]
fn durable_claim_persists_across_full_cache_deletion_and_enforces_ownership() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    for id in ["dur-1", "dur-2", "dur-3"] {
        create_backlog(&eng, id);
    }

    let Outcome::Lease(c_dur) = eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "dur-1".into(),
            worker_id: "w-dur".into(),
            run_id: Some("run-d1".into()),
            ttl_secs: 600,
            durable: true,
        }))
        .unwrap()
    else {
        panic!("expected Lease");
    };
    assert_eq!(c_dur.action, "claimed");

    let Outcome::Orient(o_dur) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("dur-2".into()),
            claim_worker: Some("w-orient".into()),
            claim_durable: true,
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert_eq!(o_dur.lease.as_ref().unwrap().worker_id, "w-orient");

    let Outcome::QueuePullNext(p_dur) = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some("w-pull".into()),
            run_id: None,
            ttl_secs: 600,
            durable: true,
        }))
        .unwrap()
    else {
        panic!("expected QueuePullNext");
    };
    assert!(p_dur.claimed);
    assert_eq!(p_dur.item.as_ref().unwrap().id, "dur-3");
    assert_eq!(p_dur.item.as_ref().unwrap().disk_status, "in_progress");

    assert_durable_on_disk(&eng);
    assert_durable_survives_cache_wipe(&kb_dir, &cache_dir, eng);
}

fn assert_durable_on_disk(eng: &Engine) {
    let e1 = if let Outcome::Entry(e) = eng
        .execute(Request::Get(GetRequest {
            id: "dur-1".into(),
            ..Default::default()
        }))
        .unwrap()
    {
        Some(e)
    } else {
        None
    }
    .unwrap();
    assert_eq!(e1.fields.get("status"), Some(&json!("in_progress")));
    assert_eq!(e1.fields.get("assignee"), Some(&json!("w-dur")));

    let m1 = if let Outcome::Meta(m) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "dur-1".into(),
            kind: Some(MetaKind::WorkLog),
        }))
        .unwrap()
    {
        Some(m)
    } else {
        None
    }
    .unwrap();
    assert!(m1
        .records
        .iter()
        .any(|r| r.record.data.contains_key("durable_claim")));
}

fn ready_ids(eng: &Engine) -> Vec<String> {
    let r = if let Outcome::QueueReady(r) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    {
        Some(r)
    } else {
        None
    }
    .unwrap();
    r.items.into_iter().map(|i| i.id).collect()
}

fn assert_durable_survives_cache_wipe(kb_dir: &Path, cache_dir: &Path, eng: Engine) {
    drop(eng);
    std::fs::remove_dir_all(cache_dir).unwrap();
    let rebuilt = Engine::new(kb_dir).with_cache_dir(cache_dir);

    assert!(ready_ids(&rebuilt).is_empty());

    let chk = if let Outcome::QueueCheckReady(c) = rebuilt
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: "dur-1".into(),
        }))
        .unwrap()
    {
        Some(c)
    } else {
        None
    }
    .unwrap();
    assert!(!chk.ready);
    assert!(chk.reasons.iter().any(|r| r.contains("w-dur")));

    assert_eq!(
        rebuilt
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: "dur-1".into(),
                worker_id: "rival".into(),
                run_id: None,
                ttl_secs: 300,
                durable: false,
            }))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );
    assert_eq!(
        rebuilt
            .execute(Request::QueueRelease(QueueReleaseRequest {
                kb: None,
                id: "dur-1".into(),
                worker_id: Some("rival".into()),
                force: false,
            }))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );

    let re_claim = if let Outcome::Lease(l) = rebuilt
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "dur-1".into(),
            worker_id: "w-dur".into(),
            run_id: None,
            ttl_secs: 600,
            durable: true,
        }))
        .unwrap()
    {
        Some(l)
    } else {
        None
    }
    .unwrap();
    assert_eq!(re_claim.action, "renewed");

    let rel = if let Outcome::Lease(l) = rebuilt
        .execute(Request::QueueRelease(QueueReleaseRequest {
            kb: None,
            id: "dur-1".into(),
            worker_id: Some("w-dur".into()),
            force: false,
        }))
        .unwrap()
    {
        Some(l)
    } else {
        None
    }
    .unwrap();
    assert_eq!(rel.action, "released");
    assert_eq!(ready_ids(&rebuilt), vec!["dur-1"]);
}
