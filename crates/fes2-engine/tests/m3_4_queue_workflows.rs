#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, MetaKind, MetaListRequest,
    Outcome, Principal, QueueAbsorbRequest, QueueAsksOutcome, QueueAsksRequest,
    QueueCheckReadyOutcome, QueueCheckReadyRequest, QueueClaimRequest, QueueOldestRequest,
    QueueParkRequest, QueuePullNextOutcome, QueuePullNextRequest, QueueRetestDueRequest,
    QueueReviewOutcome, QueueReviewQueueRequest, QueueReviewRequest, QueueSubmitRequest, Request,
    ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

fn init_sw_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    let engine = Engine::new(kb_dir).with_cache_dir(cache_dir);
    engine
        .execute(Request::Init(InitRequest {
            dir: kb_dir.to_path_buf(),
            name: Some("proj".to_owned()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    engine
}

fn create_backlog(
    engine: &Engine,
    id: &str,
    status: &str,
    extra: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    let mut fields = BTreeMap::from([
        ("kind".to_owned(), json!("feature")),
        ("status".to_owned(), json!(status)),
    ]);
    fields.extend(extra);
    engine
        .execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "backlog_item".to_owned(),
            id: Some(id.to_owned()),
            title: format!("Item {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: body.to_owned(),
            dry_run: false,
        }))
        .unwrap();
}

macro_rules! unwrap_outcome {
    ($expr:expr, $variant:path) => {{
        if let $variant(val) = $expr {
            Some(val)
        } else {
            None
        }
        .unwrap()
    }};
}

fn check_ready(engine: &Engine, id: &str) -> QueueCheckReadyOutcome {
    let out = engine
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: None,
            id: id.into(),
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::QueueCheckReady)
}

fn pull_next(engine: &Engine, worker: &str) -> QueuePullNextOutcome {
    let out = engine
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some(worker.into()),
            run_id: None,
            ttl_secs: 300,
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::QueuePullNext)
}

fn review_item(
    engine: &Engine,
    id: &str,
    verdict: ReviewVerdict,
    reason: Option<&str>,
) -> Result<QueueReviewOutcome, fes2_model::FesError> {
    let out = engine.execute(Request::QueueReview(QueueReviewRequest {
        kb: None,
        id: id.into(),
        verdict,
        reviewer: Some("rev-1".into()),
        reason: reason.map(str::to_owned),
        expect_hash: None,
    }))?;
    Ok(unwrap_outcome!(out, Outcome::QueueReview))
}

fn asks(engine: &Engine, for_actor: Option<&str>, kind: Option<&str>) -> QueueAsksOutcome {
    let out = engine
        .execute(Request::QueueAsks(QueueAsksRequest {
            kb: None,
            for_actor: for_actor.map(str::to_owned),
            kind: kind.map(str::to_owned),
            limit: 25,
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::QueueAsks)
}

fn submit_item(
    engine: &Engine,
    id: &str,
    worker: Option<&str>,
    note: Option<&str>,
) -> Result<fes2_model::LeaseOutcome, fes2_model::FesError> {
    let out = engine.execute(Request::QueueSubmit(QueueSubmitRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.map(str::to_owned),
        note: note.map(str::to_owned),
        expect_hash: None,
    }))?;
    Ok(unwrap_outcome!(out, Outcome::Lease))
}

fn retest_due_ids(engine: &Engine, undated: bool) -> Vec<String> {
    let out = engine
        .execute(Request::QueueRetestDue(QueueRetestDueRequest {
            kb: None,
            undated,
            limit: 10,
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::QueueRetestDue)
        .items
        .into_iter()
        .map(|i| i.item.id)
        .collect()
}

#[test]
fn check_ready_diagnoses_status_lease_blockers_park_and_gates() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: gated
relations:
  blocked_by: { inverse: blocks }
  depends_on: { inverse: depended_on_by }
types:
  backlog_item:
    default_path: "backlog/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        board:
          gates:
            ready: [no_unresolved_blockers, "has_section:Acceptance Criteria"]
    state_machine:
      field: status
      initial: proposed
      settled: [done]
      states: [proposed, accepted, in_progress, review, done]
    fields:
      kind: { type: text }
      status: { type: select, options: [proposed, accepted, in_progress, review, done], default: proposed, required: true }
      priority: { type: select, options: [critical, high, medium, low], default: medium }
      rank: { type: number, default: 0 }
      blocked_by: { type: ref_list, target_types: [backlog_item], inverse: blocks }
      depends_on: { type: ref_list, target_types: [backlog_item], inverse: depended_on_by }
      parked_awaiting: { type: text }
      retest_after: { type: date }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    create_backlog(&engine, "b-prop", "proposed", BTreeMap::new(), "Prop.");
    create_backlog(
        &engine,
        "b-blocked",
        "accepted",
        BTreeMap::from([
            ("blocked_by".into(), json!(["b-prop"])),
            ("depends_on".into(), json!(["b-prop"])),
            ("parked_awaiting".into(), json!("api-key")),
        ]),
        "Missing acceptance section.",
    );
    create_backlog(
        &engine,
        "b-ready",
        "accepted",
        BTreeMap::new(),
        "## Acceptance Criteria\n\n- Works.\n",
    );

    let c_prop = check_ready(&engine, "b-prop");
    assert!(!c_prop.ready);
    assert_eq!(c_prop.status, "proposed");
    assert!(c_prop.reasons.iter().any(|r| r.contains("proposed")));

    let c_blk = check_ready(&engine, "b-blocked");
    assert!(!c_blk.ready);
    assert_eq!(c_blk.unresolved_blocked_by, vec!["b-prop"]);
    assert_eq!(c_blk.unresolved_depends_on, vec!["b-prop"]);
    assert!(c_blk
        .missing_gates
        .contains(&"no_unresolved_blockers".to_owned()));
    assert!(c_blk
        .missing_gates
        .contains(&"has_section:Acceptance Criteria".to_owned()));
    assert_eq!(c_blk.parked_awaiting.as_deref(), Some("api-key"));

    let c_ok = check_ready(&engine, "b-ready");
    assert!(c_ok.ready);
    assert!(c_ok.reasons.is_empty());

    engine
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "b-ready".into(),
            worker_id: "w-check".into(),
            run_id: None,
            ttl_secs: 600,
        }))
        .unwrap();
    let c_leased = check_ready(&engine, "b-ready");
    assert!(!c_leased.ready);
    assert_eq!(
        c_leased.active_lease.as_ref().map(|l| l.worker_id.as_str()),
        Some("w-check")
    );
    assert!(c_leased.lease_ttl_remaining_secs.is_some());
}

#[test]
fn pull_next_handles_empty_queue_and_concurrent_single_winner_race() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let engine = init_sw_kb(&kb_dir, &cache_dir);

    let empty = pull_next(&engine, "w0");
    assert!(!empty.claimed);
    assert!(empty.item.is_none());
    assert!(empty.lease.is_none());

    create_backlog(
        &engine,
        "race-1",
        "accepted",
        BTreeMap::from([("priority".into(), json!("critical"))]),
        "Race item.",
    );

    let workers = 6usize;
    let barrier = Arc::new(Barrier::new(workers));
    let mut results = Vec::new();
    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for idx in 0..workers {
            let b = Arc::clone(&barrier);
            let kb_p = kb_dir.clone();
            let cache_p = cache_dir.clone();
            handles.push(s.spawn(move || {
                let eng = Engine::new(&kb_p).with_cache_dir(&cache_p);
                b.wait();
                eng.execute(Request::QueuePullNext(QueuePullNextRequest {
                    kb: None,
                    worker_id: Some(format!("worker-{idx}")),
                    run_id: None,
                    ttl_secs: 300,
                }))
            }));
        }
        for h in handles {
            results.push(h.join().unwrap());
        }
    });

    let winners: Vec<_> = results
        .iter()
        .filter_map(|r| match r {
            Ok(Outcome::QueuePullNext(p)) if p.claimed => Some(p),
            _ => None,
        })
        .collect();
    assert_eq!(winners.len(), 1, "expected exactly 1 winner: {results:?}");
    assert_eq!(
        winners[0].item.as_ref().map(|i| i.id.as_str()),
        Some("race-1")
    );
    for r in &results {
        if let Err(err) = r {
            assert_eq!(err.code, ErrorCode::LeaseHeld, "unexpected error: {err:?}");
        }
    }
}

#[test]
fn submit_review_and_transition_record_structured_work_log_and_enforce_reason() {
    let tmp = TempDir::new().unwrap();
    let engine = init_sw_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));
    create_backlog(&engine, "t-flow", "accepted", BTreeMap::new(), "Flow.");

    let Outcome::QueuePullNext(pulled) = engine
        .execute_as(
            &Principal::local("dev-1"),
            Request::QueuePullNext(QueuePullNextRequest {
                kb: None,
                worker_id: Some("dev-1".into()),
                run_id: None,
                ttl_secs: 300,
            }),
        )
        .unwrap()
    else {
        panic!("expected QueuePullNext");
    };
    assert!(pulled.claimed);

    let hijack = submit_item(&engine, "t-flow", Some("other-worker"), Some("hijack")).unwrap_err();
    assert_eq!(hijack.code, ErrorCode::LeaseHeld);

    let sub = submit_item(&engine, "t-flow", Some("dev-1"), Some("Implemented slice")).unwrap();
    assert_eq!(sub.action, "transition:review");
    assert!(sub.lease.is_none());

    let Outcome::QueueReviewQueue(rq) = engine
        .execute(Request::QueueReviewQueue(QueueReviewQueueRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueReviewQueue");
    };
    assert_eq!(rq.total, 1);
    assert_eq!(rq.items[0].id, "t-flow");

    let no_reason = review_item(&engine, "t-flow", ReviewVerdict::ChangesRequested, None)
        .expect_err("changes_requested without reason must fail");
    assert_eq!(no_reason.code, ErrorCode::TransitionDenied);

    let chg = review_item(
        &engine,
        "t-flow",
        ReviewVerdict::ChangesRequested,
        Some("Add edge test"),
    )
    .unwrap();
    assert_eq!(chg.verdict, ReviewVerdict::ChangesRequested);
    assert_eq!(chg.from_status, "review");
    assert_eq!(chg.to_status, "accepted");

    submit_item(&engine, "t-flow", Some("dev-1"), None).unwrap();
    let app = review_item(&engine, "t-flow", ReviewVerdict::Approved, Some("LGTM")).unwrap();
    assert_eq!(app.to_status, "done");

    let Outcome::Meta(meta) = engine
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "t-flow".into(),
            kind: None,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    let work_logs: Vec<_> = meta
        .records
        .iter()
        .filter(|r| r.record.kind == MetaKind::WorkLog)
        .collect();
    assert_eq!(work_logs.len(), 4);
    assert_eq!(
        work_logs[0].record.data.get("transition"),
        Some(&json!({"from": "accepted", "to": "review"}))
    );
    assert_eq!(
        work_logs[1].record.data.get("reason"),
        Some(&json!("Add edge test"))
    );
    assert!(!work_logs[2].record.data.contains_key("reason"));
    assert_eq!(
        work_logs[3].record.data.get("transition"),
        Some(&json!({"from": "review", "to": "done"}))
    );
    let reviews: Vec<_> = meta
        .records
        .iter()
        .filter(|r| r.record.kind == MetaKind::Review)
        .collect();
    assert_eq!(reviews.len(), 2);
    assert_eq!(
        reviews[0].record.verdict.as_deref(),
        Some("changes_requested")
    );
    assert_eq!(reviews[1].record.verdict.as_deref(), Some("approved"));
}

#[test]
fn oldest_orders_ready_items_by_date_and_mtime_preventing_starvation() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: aged
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable: { state: status, dispatchable_states: [accepted] }
    state_machine: { field: status, initial: accepted, settled: [done], states: [accepted, done] }
    fields:
      status: { type: select, options: [accepted, done], default: accepted, required: true }
      priority: { type: select, options: [critical, high, medium, low], default: medium }
      created: { type: date }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    let engine = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    for (id, prio, created) in [
        ("t-new-crit", "critical", Some("2026-12-01")),
        ("t-old-low", "low", Some("2025-01-15")),
        ("t-mtime", "high", None),
    ] {
        let mut fields = BTreeMap::from([
            ("status".into(), json!("accepted")),
            ("priority".into(), json!(prio)),
        ]);
        if let Some(d) = created {
            fields.insert("created".into(), json!(d));
        }
        engine
            .execute(Request::Create(CreateRequest {
                kb: None,
                entry_type: "task".into(),
                id: Some(id.into()),
                title: id.into(),
                summary: None,
                tags: Vec::new(),
                fields,
                body: "Body.".into(),
                dry_run: false,
            }))
            .unwrap();
    }

    let Outcome::QueueOldest(oldest) = engine
        .execute(Request::QueueOldest(QueueOldestRequest {
            kb: None,
            limit: 10,
        }))
        .unwrap()
    else {
        panic!("expected QueueOldest");
    };
    let ids: Vec<&str> = oldest.items.iter().map(|i| i.item.id.as_str()).collect();
    assert_eq!(ids, vec!["t-old-low", "t-new-crit", "t-mtime"]);
}

#[test]
fn park_retest_due_asks_and_absorb_preserving_md_mtime() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let engine = init_sw_kb(&kb_dir, &tmp.path().join("cache"));

    for id in ["p-due", "p-future", "p-undated"] {
        create_backlog(&engine, id, "accepted", BTreeMap::new(), id);
    }
    create_backlog(
        &engine,
        "a-structured",
        "accepted",
        BTreeMap::from([(
            "ask".into(),
            json!({
                "for": "maintainer",
                "kind": "approval",
                "unblocks": ["p-due"],
                "cost": "5m",
                "expires": "2026-12-31",
                "dedupe": "ask-key-1"
            }),
        )]),
        "Needs approval.",
    );
    create_backlog(
        &engine,
        "a-settled",
        "done",
        BTreeMap::from([(
            "ask".into(),
            json!({ "for": "maintainer", "kind": "approval" }),
        )]),
        "Done.",
    );

    for (id, awaiting, retest) in [
        ("p-due", "external-vendor", Some("2020-01-01")),
        ("p-future", "external-vendor", Some("2099-01-01")),
        ("p-undated", "alice", None),
    ] {
        engine
            .execute(Request::QueuePark(QueueParkRequest {
                kb: None,
                id: id.into(),
                awaiting: awaiting.into(),
                retest_after: retest.map(str::to_owned),
                expect_hash: None,
            }))
            .unwrap();
    }

    assert_eq!(retest_due_ids(&engine, false), vec!["p-due"]);
    assert_eq!(retest_due_ids(&engine, true), vec!["p-undated"]);

    let all_asks = asks(&engine, None, None);
    assert_eq!(all_asks.total, 4);
    assert!(!all_asks.items.iter().any(|i| i.id == "a-settled"));

    let maint = asks(&engine, Some("maintainer"), Some("approval"));
    assert_eq!(maint.total, 1);
    assert_eq!(maint.items[0].id, "a-structured");
    assert_eq!(maint.items[0].ask.unblocks, vec!["p-due"]);
    assert!(!maint.items[0].from_fallback);

    let alice = asks(&engine, Some("alice"), None);
    assert_eq!(alice.total, 1);
    assert_eq!(alice.items[0].id, "p-undated");
    assert!(alice.items[0].from_fallback);

    assert_absorb_preserves_md(&engine, &kb_dir, "a-structured");
}

fn get_entry_hash(engine: &Engine, id: &str) -> String {
    let out = engine
        .execute(Request::Get(GetRequest {
            id: id.into(),
            ..Default::default()
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::Entry).content_hash
}

fn assert_absorb_preserves_md(engine: &Engine, kb_dir: &Path, id: &str) {
    let md_path = kb_dir.join("backlog").join(format!("{id}.md"));
    let before_bytes = std::fs::read(&md_path).unwrap();
    let before_mtime = std::fs::metadata(&md_path).unwrap().modified().unwrap();
    let before_hash = get_entry_hash(engine, id);

    std::thread::sleep(std::time::Duration::from_millis(20));
    let abs_out = engine
        .execute(Request::QueueAbsorb(QueueAbsorbRequest {
            kb: None,
            id: id.into(),
            worker_id: Some("triage-bot".into()),
            note: "Absorbed into release plan".into(),
        }))
        .unwrap();
    let abs_meta = unwrap_outcome!(abs_out, Outcome::Meta);
    assert!(abs_meta
        .records
        .iter()
        .any(|r| r.record.kind == MetaKind::Absorption && r.record.author == "triage-bot"));

    assert_eq!(before_bytes, std::fs::read(&md_path).unwrap());
    assert_eq!(
        before_mtime,
        std::fs::metadata(&md_path).unwrap().modified().unwrap()
    );
    assert_eq!(before_hash, get_entry_hash(engine, id));
}
