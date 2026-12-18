#![allow(clippy::unwrap_used)]

use chrono::{Duration, FixedOffset, Utc};
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, Outcome, QueueClaimRequest,
    QueueParkRequest, QueuePullNextRequest, QueueRetestDueRequest, QueueReviewRequest, Request,
    ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use tempfile::TempDir;

fn init_sw_kb() -> (TempDir, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Init(InitRequest {
        dir: kb_dir,
        name: Some("sw".into()),
        template: InitTemplate::Software,
    }))
    .unwrap();
    (tmp, eng)
}

fn create_accepted_backlog(eng: &Engine, id: &str, extra: BTreeMap<String, serde_json::Value>) {
    let mut fields = BTreeMap::from([
        ("kind".into(), json!("feature")),
        ("status".into(), json!("accepted")),
        ("priority".into(), json!("medium")),
    ]);
    fields.extend(extra);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "backlog_item".into(),
        id: Some(id.into()),
        title: format!("Item {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "## Acceptance Criteria\n\nDone.\n".into(),
        dry_run: false,
    }))
    .unwrap();
}

#[test]
fn retest_due_converts_non_utc_rfc3339_offsets_to_utc_date() {
    let (_tmp, eng) = init_sw_kb();
    let today_utc = Utc::now().date_naive();
    let due_utc_instant = today_utc
        .and_hms_opt(22, 0, 0)
        .unwrap()
        .and_utc()
        .with_timezone(&FixedOffset::east_opt(5 * 3600).unwrap())
        .to_rfc3339();
    let future_utc_instant = (today_utc + Duration::days(1))
        .and_hms_opt(1, 0, 0)
        .unwrap()
        .and_utc()
        .with_timezone(&FixedOffset::west_opt(5 * 3600).unwrap())
        .to_rfc3339();

    create_accepted_backlog(
        &eng,
        "item-due-tz",
        BTreeMap::from([
            ("parked_awaiting".into(), json!("external")),
            ("retest_after".into(), json!(due_utc_instant)),
        ]),
    );
    create_accepted_backlog(
        &eng,
        "item-future-tz",
        BTreeMap::from([
            ("parked_awaiting".into(), json!("external")),
            ("retest_after".into(), json!(future_utc_instant)),
        ]),
    );

    let Outcome::QueueRetestDue(due) = eng
        .execute(Request::QueueRetestDue(QueueRetestDueRequest {
            kb: None,
            undated: false,
            limit: 0,
        }))
        .unwrap()
    else {
        panic!("expected QueueRetestDue");
    };
    let ids: Vec<&str> = due.items.iter().map(|i| i.item.id.as_str()).collect();
    assert!(ids.contains(&"item-due-tz"), "got {ids:?}");
    assert!(!ids.contains(&"item-future-tz"), "got {ids:?}");
}

#[test]
fn park_normalizes_unpadded_retest_after_date_and_review_requires_review_state() {
    let (_tmp, eng) = init_sw_kb();
    create_accepted_backlog(&eng, "item-park", BTreeMap::new());
    create_accepted_backlog(&eng, "item-not-review", BTreeMap::new());

    eng.execute(Request::QueuePark(QueueParkRequest {
        kb: None,
        id: "item-park".into(),
        worker_id: None,
        awaiting: "upstream".into(),
        retest_after: Some("2026-2-5".into()),
        expect_hash: None,
        force: false,
    }))
    .unwrap();

    let Outcome::Entry(entry) = eng
        .execute(Request::Get(GetRequest {
            kb: None,
            id: "item-park".into(),
            include_fields: true,
            max_body_lines: None,
            from_index: false,
            with_meta_fields: false,
            outline: false,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(entry.fields.get("retest_after"), Some(&json!("2026-02-05")));

    let err = eng
        .execute(Request::QueueReview(QueueReviewRequest {
            kb: None,
            id: "item-not-review".into(),
            verdict: ReviewVerdict::Approved,
            reviewer: Some("rev-1".into()),
            reason: None,
            expect_hash: None,
            force: false,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::TransitionDenied);
}

#[test]
fn excessive_lease_ttl_returns_invalid_argument_without_panicking() {
    let (_tmp, eng) = init_sw_kb();
    create_accepted_backlog(&eng, "item-ttl", BTreeMap::new());

    let claim_err = eng
        .execute(Request::QueueClaim(QueueClaimRequest {
            kb: None,
            id: "item-ttl".into(),
            worker_id: "worker-a".into(),
            run_id: None,
            ttl_secs: Some(u64::MAX),
            durable: false,
        }))
        .unwrap_err();
    assert_eq!(claim_err.code, ErrorCode::InvalidArgument);

    let pull_err = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: None,
            worker_id: Some("worker-a".into()),
            run_id: None,
            ttl_secs: Some(u64::MAX),
            durable: false,
            ..QueuePullNextRequest::default()
        }))
        .unwrap_err();
    assert_eq!(pull_err.code, ErrorCode::InvalidArgument);
}
