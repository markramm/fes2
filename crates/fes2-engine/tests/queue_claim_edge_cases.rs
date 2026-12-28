#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, LeaseOutcome, MetaKind,
    MetaListRequest, OrientRequest, Outcome, Principal, QueueClaimRequest, QueueHeartbeatRequest,
    QueueParkRequest, QueuePullNextRequest, QueueReadyRequest, QueueReleaseRequest,
    QueueSubmitRequest, QueueTransitionRequest, Request,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Barrier};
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
    etype: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: etype.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Task {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn create_backlog(eng: &Engine, id: &str, status: &str) {
    create_entry(
        eng,
        "backlog_item",
        id,
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!(status)),
        ]),
        "Body.",
    );
}

fn exec_lease(eng: &Engine, principal: Option<&Principal>, req: Request) -> LeaseOutcome {
    let out = match principal {
        Some(p) => eng.execute_as(p, req).unwrap(),
        None => eng.execute(req).unwrap(),
    };
    if let Outcome::Lease(l) = out {
        Some(l)
    } else {
        None
    }
    .unwrap()
}

fn durable_claim_count(eng: &Engine, id: &str) -> usize {
    let Outcome::Meta(meta) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: id.into(),
            kind: Some(MetaKind::WorkLog),
            stale_only: false,
        }))
        .unwrap()
    else {
        unreachable!("expected Meta");
    };
    meta.records
        .iter()
        .filter(|r| r.record.data.contains_key("durable_claim"))
        .count()
}

fn entry_field(eng: &Engine, id: &str, field: &str) -> Option<serde_json::Value> {
    let Outcome::Entry(e) = eng
        .execute(Request::Get(GetRequest {
            id: id.into(),
            ..Default::default()
        }))
        .unwrap()
    else {
        unreachable!("expected Entry");
    };
    e.fields.get(field).cloned()
}

fn ready_ids(eng: &Engine) -> Vec<String> {
    let Outcome::QueueReady(r) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 20,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        unreachable!("expected QueueReady");
    };
    r.items.into_iter().map(|i| i.id).collect()
}

fn claim_req(
    id: &str,
    worker: &str,
    run_id: Option<&str>,
    ttl_secs: u64,
    durable: bool,
) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: run_id.map(str::to_owned),
        ttl_secs: Some(ttl_secs),
        durable,
    })
}

fn release_req(id: &str, worker: &str, force: bool) -> Request {
    Request::QueueRelease(QueueReleaseRequest {
        kb: None,
        id: id.into(),
        worker_id: Some(worker.into()),
        force,
    })
}

fn transition_req(id: &str, to_status: &str, worker: &str, force: bool) -> Request {
    Request::QueueTransition(QueueTransitionRequest {
        kb: None,
        id: id.into(),
        to_status: to_status.into(),
        worker_id: Some(worker.into()),
        reason: None,
        expect_hash: None,
        release_lease: true,
        force,
    })
}

fn park_req(id: &str, worker: &str, force: bool) -> Request {
    Request::QueuePark(QueueParkRequest {
        kb: None,
        id: id.into(),
        worker_id: Some(worker.into()),
        awaiting: "ops".into(),
        retest_after: None,
        expect_hash: None,
        force,
    })
}

fn submit_req(id: &str, worker: &str, force: bool) -> Request {
    Request::QueueSubmit(QueueSubmitRequest {
        kb: None,
        id: id.into(),
        worker_id: Some(worker.into()),
        note: Some("work".into()),
        expect_hash: None,
        force,
    })
}

#[test]
fn same_holder_reclaim_covers_ephemeral_durable_upgrade_in_progress_and_post_wipe() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    create_backlog(&eng, "t-up", "accepted");
    create_backlog(&eng, "t-dur", "accepted");

    // 1. Ephemeral claim -> same-holder renew -> upgrade to --durable
    let c1 = exec_lease(
        &eng,
        None,
        claim_req("t-up", "w1", Some("run-1"), 300, false),
    );
    assert_eq!(c1.action, "claimed");
    let l1 = c1.lease.unwrap();
    let c2 = exec_lease(&eng, None, claim_req("t-up", "w1", None, 600, false));
    assert_eq!(c2.action, "renewed");
    let l2 = c2.lease.unwrap();
    assert_eq!(l2.claimed_at, l1.claimed_at);
    assert_eq!(l2.run_id.as_deref(), Some("run-1"));
    assert!(l2.expires_at > l1.expires_at);

    let c_up = exec_lease(&eng, None, claim_req("t-up", "w1", None, 900, true));
    assert_eq!(c_up.action, "renewed");
    assert_eq!(
        entry_field(&eng, "t-up", "status"),
        Some(json!("in_progress"))
    );
    assert_eq!(entry_field(&eng, "t-up", "assignee"), Some(json!("w1")));
    assert_eq!(durable_claim_count(&eng, "t-up"), 1);

    // 2. Durable claim -> same-holder re-claim while status is in_progress (before wipe)
    let d1 = exec_lease(
        &eng,
        None,
        claim_req("t-dur", "w1", Some("run-d"), 300, true),
    );
    assert_eq!(d1.action, "claimed");
    let d_re_dur = exec_lease(&eng, None, claim_req("t-dur", "w1", None, 600, true));
    assert_eq!(d_re_dur.action, "renewed");
    assert_eq!(
        d_re_dur.lease.as_ref().unwrap().run_id.as_deref(),
        Some("run-d")
    );
    let d_re_eph = exec_lease(&eng, None, claim_req("t-dur", "w1", None, 900, false));
    assert_eq!(d_re_eph.action, "renewed");
    assert_eq!(durable_claim_count(&eng, "t-dur"), 1);

    // 3. Full cache wipe -> same-holder re-claim succeeds via claim & orient --claim
    drop(eng);
    std::fs::remove_dir_all(&cache_dir).unwrap();
    let rebuilt = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let post_eph = exec_lease(&rebuilt, None, claim_req("t-up", "w1", None, 600, false));
    assert_eq!(post_eph.action, "renewed");
    assert_eq!(durable_claim_count(&rebuilt, "t-up"), 1);

    let Outcome::Orient(o_renew) = rebuilt
        .execute(Request::Orient(OrientRequest {
            profile: Some("t-dur".into()),
            claim_worker: Some("w1".into()),
            claim_durable: true,
            claim_ttl_secs: Some(600),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        unreachable!("expected Orient");
    };
    assert_eq!(o_renew.lease.as_ref().unwrap().worker_id, "w1");
    assert_eq!(durable_claim_count(&rebuilt, "t-dur"), 1);
    assert_eq!(
        rebuilt
            .execute(claim_req("t-dur", "w2", None, 300, false))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );
}

fn assert_rival_refused_all_verbs(eng: &Engine, kb_dir: &Path, id: &str, check_hb: bool) {
    let md_path = kb_dir.join("backlog").join(format!("{id}.md"));
    let before = std::fs::read(&md_path).unwrap();
    let rival = Principal::local("w2");
    let mut reqs = vec![
        release_req(id, "w2", false),
        transition_req(id, "review", "w2", false),
        park_req(id, "w2", false),
        submit_req(id, "w2", false),
    ];
    if check_hb {
        reqs.push(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: id.into(),
            worker_id: "w2".into(),
            ttl_secs: Some(600),
        }));
    }
    for req in reqs {
        let err = eng.execute_as(&rival, req).unwrap_err();
        assert_eq!(err.code, ErrorCode::LeaseHeld, "id={id}: {err}");
        assert_eq!(err.code.exit_category().exit_code(), 4);
    }
    assert_eq!(std::fs::read(&md_path).unwrap(), before);
}

fn assert_force_overrides_all_four_verbs(
    eng: &Engine,
    [id_rel, id_tr, id_park, id_sub]: [&str; 4],
) {
    let rival = Principal::local("w2");
    let rel = exec_lease(eng, Some(&rival), release_req(id_rel, "w2", true));
    assert_eq!(rel.action, "released");
    assert_eq!(entry_field(eng, id_rel, "status"), Some(json!("accepted")));

    let tr = exec_lease(
        eng,
        Some(&rival),
        transition_req(id_tr, "review", "w2", true),
    );
    assert_eq!(tr.action, "transition:review");
    assert!(tr.lease.is_none());

    eng.execute_as(&rival, park_req(id_park, "w2", true))
        .unwrap();
    assert_eq!(
        entry_field(eng, id_park, "parked_awaiting"),
        Some(json!("ops"))
    );

    let sub = exec_lease(eng, Some(&rival), submit_req(id_sub, "w2", true));
    assert_eq!(sub.action, "transition:review");
    assert!(sub.lease.is_none());
}

#[test]
fn non_holder_refusal_and_force_override_across_all_verbs_wal_and_durable() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = (tmp.path().join("kb"), tmp.path().join("cache"));
    let eng = init_sw_kb(&kb_dir, &cache_dir, "sw");
    let wal_ids = ["w-rel", "w-tr", "w-park", "w-sub"];
    let dur_ids = ["d-rel", "d-tr", "d-park", "d-sub"];

    for id in wal_ids.into_iter().chain(dur_ids) {
        create_backlog(&eng, id, "accepted");
    }
    for id in wal_ids {
        exec_lease(&eng, None, claim_req(id, "w1", None, 300, false));
    }
    for id in dur_ids {
        exec_lease(&eng, None, claim_req(id, "w1", None, 300, true));
    }

    let hb = exec_lease(
        &eng,
        None,
        Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: None,
            id: "w-rel".into(),
            worker_id: "w1".into(),
            ttl_secs: Some(900),
        }),
    );
    assert_eq!(hb.action, "heartbeat");
    assert_rival_refused_all_verbs(&eng, &kb_dir, "w-rel", true);
    assert_rival_refused_all_verbs(&eng, &kb_dir, "d-rel", true);
    assert_force_overrides_all_four_verbs(&eng, wal_ids);

    // Wipe cache so ONLY durable disk claims remain, then verify rival refusal + forced overrides
    drop(eng);
    std::fs::remove_dir_all(&cache_dir).unwrap();
    let rebuilt = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    assert_rival_refused_all_verbs(&rebuilt, &kb_dir, "d-rel", false);
    assert_force_overrides_all_four_verbs(&rebuilt, dur_ids);
    assert_eq!(ready_ids(&rebuilt), vec!["d-rel", "w-rel"]);
}

const PROFILE_GATED_YAML: &str = r#"version: 2
name: prof_gated
relations:
  blocked_by: { inverse: blocks }
orient_profiles:
  dev:
    budget_words: 1500
    sections:
      - { name: focal, source: entry, id: "{id}" }
types:
  note:
    default_path: "notes/{id}.md"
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
      settled: [done]
      states: [proposed, accepted, in_progress, done]
    fields:
      status: { type: select, options: [proposed, accepted, in_progress, done], default: proposed, required: true }
      blocked_by: { type: ref_list, target_types: [task], inverse: blocks }
      parked_awaiting: { type: text }
"#;

#[test]
fn profile_orient_claim_enforces_gates_and_durable_without_claim_is_invalid() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), PROFILE_GATED_YAML).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    let ok = "## Acceptance Criteria\n\n- Ready.\n";

    create_entry(&eng, "note", "n-plain", BTreeMap::new(), "Note.");
    for (id, st, extra, body) in [
        ("t-done", "done", None, ok),
        ("t-prop", "proposed", None, ok),
        (
            "t-park",
            "accepted",
            Some(("parked_awaiting", json!("ops"))),
            ok,
        ),
        (
            "t-blk",
            "accepted",
            Some(("blocked_by", json!(["t-prop"]))),
            ok,
        ),
        ("t-nosec", "accepted", None, "No sec."),
        ("t-ok", "accepted", None, ok),
    ] {
        let mut fields = BTreeMap::from([("status".into(), json!(st))]);
        if let Some((k, v)) = extra {
            fields.insert(k.into(), v);
        }
        create_entry(&eng, "task", id, fields, body);
    }

    for (id, expected) in [
        ("n-plain", ErrorCode::ProtocolNotBound),
        ("t-done", ErrorCode::TransitionDenied),
        ("t-prop", ErrorCode::TransitionDenied),
        ("t-park", ErrorCode::ValidationFailed),
        ("t-blk", ErrorCode::ValidationFailed),
        ("t-nosec", ErrorCode::ValidationFailed),
    ] {
        let err = eng
            .execute(Request::Orient(OrientRequest {
                profile: Some("dev".into()),
                id: Some(id.into()),
                claim_worker: Some("w1".into()),
                ..OrientRequest::default()
            }))
            .unwrap_err();
        assert_eq!(err.code, expected, "profile orient --claim {id}: {err}");
    }

    for req in [
        Request::Orient(OrientRequest {
            claim_durable: true,
            ..OrientRequest::default()
        }),
        Request::Orient(OrientRequest {
            profile: Some("dev".into()),
            id: Some("t-ok".into()),
            claim_durable: true,
            ..OrientRequest::default()
        }),
    ] {
        let err = eng.execute(req).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidArgument);
        assert_eq!(err.code.exit_category().exit_code(), 2);
    }
}

fn race_pull_next_durable(
    root: &Path,
    cache_dir: &Path,
    workers: usize,
) -> BTreeMap<String, String> {
    let barrier = Arc::new(Barrier::new(workers));
    let results: Vec<_> = std::thread::scope(|s| {
        (0..workers)
            .map(|idx| {
                let b = Arc::clone(&barrier);
                let (root_p, cache_p) = (root.to_path_buf(), cache_dir.to_path_buf());
                s.spawn(move || {
                    let eng = Engine::new(&root_p).with_cache_dir(&cache_p);
                    b.wait();
                    eng.execute(Request::QueuePullNext(QueuePullNextRequest {
                        kb: None,
                        worker_id: Some(format!("dw-{idx}")),
                        run_id: Some(format!("run-{idx}")),
                        ttl_secs: Some(300),
                        durable: true,
                        ..QueuePullNextRequest::default()
                    }))
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect()
    });

    let mut winners = BTreeMap::new();
    let mut claimed_ids = BTreeSet::new();
    for res in &results {
        match res {
            Ok(Outcome::QueuePullNext(p)) if p.claimed => {
                let item = p.item.as_ref().unwrap();
                assert_eq!(item.kb, "rw", "must never pull from read_only KB");
                assert_eq!(item.disk_status, "in_progress");
                assert!(
                    claimed_ids.insert(item.id.clone()),
                    "double claim: {results:?}"
                );
                winners.insert(item.id.clone(), p.lease.as_ref().unwrap().worker_id.clone());
            }
            Ok(Outcome::QueuePullNext(_)) => {}
            Err(err) => assert_eq!(err.code, ErrorCode::LeaseHeld, "unexpected: {err:?}"),
            other => unreachable!("unexpected outcome: {other:?}"),
        }
    }
    winners
}

#[test]
fn pull_next_durable_enforces_readonly_kb_and_concurrent_single_winner() {
    let tmp = TempDir::new().unwrap();
    let (root, cache_dir) = (tmp.path(), tmp.path().join("cache"));
    let (ro_kb, rw_kb) = (root.join("ro-kb"), root.join("rw-kb"));

    let eng_ro = init_sw_kb(&ro_kb, &cache_dir, "ro");
    create_backlog(&eng_ro, "ro-task", "accepted");
    let raw_yaml = std::fs::read_to_string(ro_kb.join("kb.yaml")).unwrap();
    std::fs::write(
        ro_kb.join("kb.yaml"),
        format!("read_only: true\n{raw_yaml}"),
    )
    .unwrap();

    let eng_ro_reloaded = Engine::new(&ro_kb).with_cache_dir(&cache_dir);
    assert_eq!(
        eng_ro_reloaded
            .execute(Request::QueuePullNext(QueuePullNextRequest {
                kb: Some("ro".into()),
                worker_id: Some("w1".into()),
                run_id: None,
                ttl_secs: Some(300),
                durable: true,
                ..QueuePullNextRequest::default()
            }))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        eng_ro_reloaded
            .execute(claim_req("ro-task", "w1", None, 300, true))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );

    let eng_rw = init_sw_kb(&rw_kb, &cache_dir, "rw");
    create_backlog(&eng_rw, "rw-1", "accepted");
    create_backlog(&eng_rw, "rw-2", "accepted");
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"mixed\"\n\n[kbs]\nro = \"ro-kb\"\nrw = \"rw-kb\"\n",
    )
    .unwrap();

    let winners = race_pull_next_durable(root, &cache_dir, 6);
    assert_eq!(
        winners.keys().cloned().collect::<BTreeSet<_>>(),
        BTreeSet::from(["rw-1".into(), "rw-2".into()])
    );
    assert_eq!(
        entry_field(&eng_ro_reloaded, "ro-task", "status"),
        Some(json!("accepted"))
    );

    // Wipe cache and verify both concurrent durable wins survive with their exact winning assignees
    std::fs::remove_dir_all(&cache_dir).unwrap();
    let rw_rebuilt = Engine::new(&rw_kb).with_cache_dir(&cache_dir);
    for (id, winner) in &winners {
        assert_eq!(
            entry_field(&rw_rebuilt, id, "status"),
            Some(json!("in_progress"))
        );
        assert_eq!(
            entry_field(&rw_rebuilt, id, "assignee"),
            Some(json!(winner))
        );
        assert_eq!(
            rw_rebuilt
                .execute(claim_req(id, "rival", None, 300, false))
                .unwrap_err()
                .code,
            ErrorCode::LeaseHeld
        );
    }
}
