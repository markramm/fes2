#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, GetRequest, InitRequest, InitTemplate, Outcome, QueueAsksOutcome,
    QueueAsksRequest, QueueCheckReadyOutcome, QueueCheckReadyRequest, QueueClaimRequest,
    QueueParkRequest, QueuePullNextOutcome, QueuePullNextRequest, QueueReadyRequest,
    QueueRetestDueRequest, QueueReviewOutcome, QueueReviewRequest, QueueSubmitRequest, Request,
    ReviewVerdict,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

#[macro_export]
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

pub fn init_sw_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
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

pub fn create_backlog(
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

pub fn exec_ok(engine: &Engine, req: Request) -> Outcome {
    engine.execute(req).unwrap()
}

pub fn claim(
    engine: &Engine,
    id: &str,
    worker: &str,
) -> Result<fes2_model::LeaseOutcome, fes2_model::FesError> {
    let req = QueueClaimRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: false,
    };
    Ok(unwrap_outcome!(
        engine.execute(Request::QueueClaim(req))?,
        Outcome::Lease
    ))
}

pub fn park_item(
    engine: &Engine,
    id: &str,
    awaiting: &str,
    retest: Option<&str>,
) -> Result<Outcome, fes2_model::FesError> {
    engine.execute(Request::QueuePark(QueueParkRequest {
        kb: None,
        id: id.into(),
        worker_id: None,
        awaiting: awaiting.into(),
        retest_after: retest.map(str::to_owned),
        expect_hash: None,
        force: false,
    }))
}

pub fn check_ready(engine: &Engine, id: &str) -> QueueCheckReadyOutcome {
    unwrap_outcome!(
        exec_ok(
            engine,
            Request::QueueCheckReady(QueueCheckReadyRequest {
                kb: None,
                id: id.into(),
            })
        ),
        Outcome::QueueCheckReady
    )
}

pub fn pull_next(engine: &Engine, worker: &str) -> QueuePullNextOutcome {
    let req = QueuePullNextRequest {
        kb: None,
        worker_id: Some(worker.into()),
        run_id: None,
        ttl_secs: Some(300),
        durable: false,
        ..QueuePullNextRequest::default()
    };
    unwrap_outcome!(
        exec_ok(engine, Request::QueuePullNext(req)),
        Outcome::QueuePullNext
    )
}

pub fn ready_ids(engine: &Engine) -> Vec<String> {
    let out = unwrap_outcome!(
        exec_ok(
            engine,
            Request::QueueReady(QueueReadyRequest {
                limit: 50,
                ..QueueReadyRequest::default()
            })
        ),
        Outcome::QueueReady
    );
    out.items.into_iter().map(|i| i.id).collect()
}

pub fn review_item(
    engine: &Engine,
    id: &str,
    verdict: ReviewVerdict,
    reason: Option<&str>,
) -> Result<QueueReviewOutcome, fes2_model::FesError> {
    let req = QueueReviewRequest {
        kb: None,
        id: id.into(),
        verdict,
        reviewer: Some("rev-1".into()),
        reason: reason.map(str::to_owned),
        expect_hash: None,
        force: false,
    };
    Ok(unwrap_outcome!(
        engine.execute(Request::QueueReview(req))?,
        Outcome::QueueReview
    ))
}

pub fn asks(engine: &Engine, for_actor: Option<&str>, kind: Option<&str>) -> QueueAsksOutcome {
    let req = QueueAsksRequest {
        kb: None,
        for_actor: for_actor.map(str::to_owned),
        kind: kind.map(str::to_owned),
        limit: 25,
    };
    unwrap_outcome!(exec_ok(engine, Request::QueueAsks(req)), Outcome::QueueAsks)
}

pub fn submit_item(
    engine: &Engine,
    id: &str,
    worker: Option<&str>,
    note: Option<&str>,
) -> Result<fes2_model::LeaseOutcome, fes2_model::FesError> {
    let req = QueueSubmitRequest {
        kb: None,
        id: id.into(),
        worker_id: worker.map(str::to_owned),
        note: note.map(str::to_owned),
        expect_hash: None,
        force: false,
    };
    Ok(unwrap_outcome!(
        engine.execute(Request::QueueSubmit(req))?,
        Outcome::Lease
    ))
}

pub fn retest_due_ids(engine: &Engine, undated: bool) -> Vec<String> {
    let out = unwrap_outcome!(
        exec_ok(
            engine,
            Request::QueueRetestDue(QueueRetestDueRequest {
                kb: None,
                undated,
                limit: 10,
            })
        ),
        Outcome::QueueRetestDue
    );
    out.items.into_iter().map(|i| i.item.id).collect()
}

pub fn get_entry_hash(engine: &Engine, id: &str) -> String {
    let out = engine
        .execute(Request::Get(GetRequest {
            id: id.into(),
            ..Default::default()
        }))
        .unwrap();
    unwrap_outcome!(out, Outcome::Entry).content_hash
}
