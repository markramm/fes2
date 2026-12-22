#![allow(clippy::unwrap_used)]

#[macro_use]
#[path = "m3_4_queue_workflows_helpers/mod.rs"]
mod helpers;

use chrono::{Duration, Utc};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, MetaKind, MetaListRequest, Outcome, Principal, QueueAbsorbRequest,
    QueueOldestRequest, QueuePullNextRequest, QueuePulseRequest, QueueReviewQueueRequest, Request,
    ReviewVerdict,
};
use helpers::{
    asks, check_ready, claim, create_backlog, exec_ok, get_entry_hash, init_sw_kb, park_item,
    pull_next, ready_ids, retest_due_ids, review_item, submit_item,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Barrier};
use tempfile::TempDir;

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

    claim(&engine, "b-ready", "w-check").unwrap();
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
    assert!(empty.item.is_none() && empty.lease.is_none());

    create_backlog(
        &engine,
        "race-1",
        "accepted",
        BTreeMap::from([("priority".into(), json!("critical"))]),
        "Race 1.",
    );
    create_backlog(
        &engine,
        "race-2",
        "accepted",
        BTreeMap::from([("priority".into(), json!("high"))]),
        "Race 2.",
    );

    let workers = 6usize;
    let barrier = Arc::new(Barrier::new(workers));
    let results: Vec<_> = std::thread::scope(|s| {
        (0..workers)
            .map(|idx| {
                let b = Arc::clone(&barrier);
                let (kb_p, cache_p) = (kb_dir.clone(), cache_dir.clone());
                s.spawn(move || {
                    let eng = Engine::new(&kb_p).with_cache_dir(&cache_p);
                    b.wait();
                    eng.execute(Request::QueuePullNext(QueuePullNextRequest {
                        kb: None,
                        worker_id: Some(format!("worker-{idx}")),
                        run_id: None,
                        ttl_secs: Some(300),
                        durable: false,
                        ..QueuePullNextRequest::default()
                    }))
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect()
    });

    let mut claimed_ids = std::collections::BTreeSet::new();
    let mut winner_count = 0usize;
    for r in &results {
        match r {
            Ok(Outcome::QueuePullNext(p)) if p.claimed => {
                winner_count += 1;
                let id = p.item.as_ref().unwrap().id.clone();
                assert!(claimed_ids.insert(id), "item claimed twice: {results:?}");
            }
            Ok(Outcome::QueuePullNext(_)) => {}
            Err(err) => {
                assert_eq!(err.code, ErrorCode::LeaseHeld, "unexpected error: {err:?}");
                assert_eq!(err.code.exit_category().exit_code(), 4);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    assert_eq!(winner_count, 2, "expected 1 winner per item: {results:?}");
    assert_eq!(claimed_ids.len(), 2);
    assert!(!pull_next(&engine, "w-after").claimed);

    let hijack = claim(&engine, "race-1", "w-hijack").unwrap_err();
    assert_eq!(hijack.code, ErrorCode::LeaseHeld);
    assert_eq!(hijack.code.exit_category().exit_code(), 4);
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
                ttl_secs: Some(300),
                durable: false,
                ..QueuePullNextRequest::default()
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

    // Claiming an item in non-dispatchable `review` state is refused
    assert_eq!(
        claim(&engine, "t-flow", "rev-lease").unwrap_err().code,
        ErrorCode::TransitionDenied
    );

    let no_reason =
        review_item(&engine, "t-flow", ReviewVerdict::ChangesRequested, None).unwrap_err();
    assert_eq!(no_reason.code, ErrorCode::TransitionDenied);
    assert_eq!(
        review_item(
            &engine,
            "t-flow",
            ReviewVerdict::ChangesRequested,
            Some("   ")
        )
        .unwrap_err()
        .code,
        ErrorCode::TransitionDenied
    );
    let still_review = check_ready(&engine, "t-flow");
    assert_eq!(still_review.status, "review");
    assert!(still_review.active_lease.is_none());

    let chg = review_item(
        &engine,
        "t-flow",
        ReviewVerdict::ChangesRequested,
        Some("Add edge test"),
    )
    .unwrap();
    assert_eq!(
        (
            chg.verdict,
            chg.from_status.as_str(),
            chg.to_status.as_str()
        ),
        (ReviewVerdict::ChangesRequested, "review", "accepted")
    );
    assert!(chg.lease.is_none());
    assert!(check_ready(&engine, "t-flow").ready);

    submit_item(&engine, "t-flow", Some("dev-1"), None).unwrap();
    let app = review_item(&engine, "t-flow", ReviewVerdict::Approved, Some("LGTM")).unwrap();
    assert_eq!(app.to_status, "done");
    verify_submit_review_meta_records(&engine, "t-flow");
}

fn verify_submit_review_meta_records(engine: &Engine, id: &str) {
    let meta = unwrap_outcome!(
        exec_ok(
            engine,
            Request::MetaList(MetaListRequest {
                kb: None,
                id: id.into(),
                kind: None,
                stale_only: false,
            })
        ),
        Outcome::Meta
    );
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

    let today = Utc::now().date_naive().format("%Y-%m-%d").to_string();
    let tomorrow = (Utc::now().date_naive() + Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    for id in ["p-due", "p-today", "p-tomorrow", "p-undated"] {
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
        BTreeMap::from([
            ("parked_awaiting".into(), json!("vendor")),
            ("retest_after".into(), json!("2020-01-01")),
            (
                "ask".into(),
                json!({ "for": "maintainer", "kind": "approval" }),
            ),
        ]),
        "Done.",
    );

    assert_eq!(
        park_item(&engine, "p-due", "vendor", Some("2026/01/01"))
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        park_item(&engine, "p-due", "   ", None).unwrap_err().code,
        ErrorCode::InvalidArgument
    );
    claim(&engine, "p-today", "w-park").unwrap();
    // Another worker cannot park an actively leased entry without --force
    assert_eq!(
        park_item(&engine, "p-today", "ops", Some(today.as_str()))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );
    engine
        .execute_as(
            &Principal::local("w-park"),
            Request::QueuePark(fes2_model::QueueParkRequest {
                kb: None,
                id: "p-today".into(),
                worker_id: Some("w-park".into()),
                awaiting: "ops".into(),
                retest_after: Some(today.clone()),
                expect_hash: None,
                force: false,
            }),
        )
        .unwrap();

    for (id, awaiting, retest) in [
        ("p-due", "external-vendor", Some("2020-01-01")),
        ("p-tomorrow", "ops", Some(tomorrow.as_str())),
        ("p-undated", "alice", None),
    ] {
        park_item(&engine, id, awaiting, retest).unwrap();
    }

    let ready = ready_ids(&engine);
    assert_eq!(ready, vec!["a-structured"]);
    let chk_today = check_ready(&engine, "p-today");
    assert!(!chk_today.ready);
    assert!(
        chk_today.active_lease.is_none(),
        "park must release active lease"
    );
    assert_eq!(chk_today.parked_awaiting.as_deref(), Some("ops"));
    assert_eq!(chk_today.retest_after.as_deref(), Some(today.as_str()));

    assert_eq!(retest_due_ids(&engine, false), vec!["p-due", "p-today"]);
    assert_eq!(retest_due_ids(&engine, true), vec!["p-undated"]);
    assert_asks_queries(&engine);
    assert_absorb_preserves_md(&engine, &kb_dir, "a-structured");
}

fn assert_asks_queries(engine: &Engine) {
    let all_asks = asks(engine, None, None);
    assert_eq!(all_asks.total, 5);
    assert!(!all_asks.items.iter().any(|i| i.id == "a-settled"));

    let maint = asks(engine, Some("maintainer"), Some("approval"));
    assert_eq!(maint.total, 1);
    assert_eq!(maint.items[0].id, "a-structured");
    assert_eq!(maint.items[0].ask.unblocks, vec!["p-due"]);
    assert!(!maint.items[0].from_fallback);

    let fallback_kind = asks(engine, None, Some("PARKED_AWAITING"));
    assert_eq!(fallback_kind.total, 4);
    assert!(fallback_kind.items.iter().all(|i| i.from_fallback));
    assert_eq!(
        asks(engine, Some("external-vendor"), Some("approval")).total,
        0
    );

    let alice = asks(engine, Some("ALICE"), None);
    assert_eq!(alice.total, 1);
    assert_eq!(alice.items[0].id, "p-undated");
    assert!(alice.items[0].from_fallback);
}

fn assert_absorb_preserves_md(engine: &Engine, kb_dir: &Path, id: &str) {
    let empty_note = engine
        .execute(Request::QueueAbsorb(QueueAbsorbRequest {
            kb: None,
            id: id.into(),
            worker_id: None,
            note: "   ".into(),
        }))
        .unwrap_err();
    assert_eq!(empty_note.code, ErrorCode::InvalidArgument);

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

    let listed = unwrap_outcome!(
        engine
            .execute(Request::MetaList(MetaListRequest {
                kb: None,
                id: id.into(),
                kind: Some(MetaKind::Absorption),
                stale_only: false,
            }))
            .unwrap(),
        Outcome::Meta
    );
    assert_eq!(listed.records.len(), 1);
    assert_eq!(listed.records[0].record.note, "Absorbed into release plan");

    let pulse = unwrap_outcome!(
        engine
            .execute(Request::QueuePulse(QueuePulseRequest {
                kb: None,
                since: None,
                limit: 10,
            }))
            .unwrap(),
        Outcome::QueuePulse
    );
    assert!(pulse
        .recent_meta
        .iter()
        .any(|ev| ev.id == id && ev.record.kind == MetaKind::Absorption));
}
