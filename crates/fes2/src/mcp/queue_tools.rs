//! Builds engine requests for the MCP tools `queue_inspect` and `queue_act`. The `action` argument
//! selects the operation, and arguments that do not belong to that operation are refused.

use crate::mcp::args::{
    merge_single_and_list, opt_bool, opt_str, opt_str_list, opt_u64, opt_usize,
    parse_mcp_where_clauses, reject_unknown_for_action, req_str, Obj,
};
use fes2_model::param_bounds::{
    invalid_enum_error, parse_review_verdict, validate_lease_ttl_secs, validate_queue_limit,
    VALID_QUEUE_ACT_ACTIONS, VALID_QUEUE_INSPECT_ACTIONS,
};
use fes2_model::{
    ChangesRequest, CommitRequest, ErrorCode, FesError, QueueAbsorbRequest, QueueAsksRequest,
    QueueBoardRequest, QueueCheckReadyRequest, QueueClaimRequest, QueueHeartbeatRequest,
    QueueOldestRequest, QueueParkRequest, QueuePullNextRequest, QueuePulseRequest,
    QueueReadyRequest, QueueReleaseRequest, QueueRetestDueRequest, QueueReviewQueueRequest,
    QueueReviewRequest, QueueSubmitRequest, QueueTransitionRequest, QueueUnparkRequest, Request,
};

pub(crate) fn build_queue_inspect(obj: &Obj) -> Result<Request, FesError> {
    let action = opt_str(obj, "action")?.unwrap_or_else(|| "board".to_owned());
    let kb = opt_str(obj, "kb")?;
    match action.as_str() {
        "board" => build_queue_inspect_board(obj, kb),
        "ready" => build_queue_inspect_ready(obj, kb),
        "check_ready" => {
            reject_unknown_for_action(
                obj,
                "queue_inspect",
                "check_ready",
                &["action", "kb", "id"],
            )?;
            Ok(Request::QueueCheckReady(QueueCheckReadyRequest {
                kb,
                id: req_str(obj, "id")?,
            }))
        }
        "review_queue" => {
            reject_unknown_for_action(
                obj,
                "queue_inspect",
                "review_queue",
                &["action", "kb", "limit"],
            )?;
            Ok(Request::QueueReviewQueue(QueueReviewQueueRequest {
                kb,
                limit: opt_queue_limit(obj, 25)?,
            }))
        }
        "oldest" => {
            reject_unknown_for_action(obj, "queue_inspect", "oldest", &["action", "kb", "limit"])?;
            Ok(Request::QueueOldest(QueueOldestRequest {
                kb,
                limit: opt_queue_limit(obj, 25)?,
            }))
        }
        "retest_due" => build_queue_inspect_retest_due(obj, kb),
        "asks" => build_queue_inspect_asks(obj, kb),
        "pulse" => build_queue_inspect_pulse(obj, kb),
        "changes" => build_queue_inspect_changes(obj, kb),
        _ => Err(invalid_enum_error(
            "queue_inspect action",
            &action,
            VALID_QUEUE_INSPECT_ACTIONS,
        )),
    }
}

fn build_queue_inspect_board(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "board",
        &[
            "action",
            "kb",
            "limit",
            "lane",
            "summary",
            "include_settled",
        ],
    )?;
    let limit = opt_usize(obj, "limit")?
        .map(|l| validate_queue_limit(l, true))
        .transpose()?;
    Ok(Request::QueueBoard(QueueBoardRequest {
        kb,
        limit,
        lane: opt_str(obj, "lane")?,
        summary: opt_bool(obj, "summary")?.unwrap_or(false),
        include_settled: opt_bool(obj, "include_settled")?.unwrap_or(false),
    }))
}

fn build_queue_inspect_retest_due(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "retest_due",
        &["action", "kb", "limit", "undated"],
    )?;
    Ok(Request::QueueRetestDue(QueueRetestDueRequest {
        kb,
        undated: opt_bool(obj, "undated")?.unwrap_or(false),
        limit: opt_queue_limit(obj, 25)?,
    }))
}

fn build_queue_inspect_asks(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "asks",
        &["action", "kb", "limit", "for", "kind"],
    )?;
    Ok(Request::QueueAsks(QueueAsksRequest {
        kb,
        for_actor: opt_str(obj, "for")?,
        kind: opt_str(obj, "kind")?,
        limit: opt_queue_limit(obj, 25)?,
    }))
}

fn build_queue_inspect_pulse(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "pulse",
        &["action", "kb", "limit", "since"],
    )?;
    Ok(Request::QueuePulse(QueuePulseRequest {
        kb,
        since: opt_str(obj, "since")?
            .as_deref()
            .map(QueuePulseRequest::parse_since)
            .transpose()?,
        limit: opt_queue_limit(obj, 50)?,
    }))
}

fn build_queue_inspect_changes(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "changes",
        &["action", "kb", "limit", "since", "git"],
    )?;
    Ok(Request::Changes(ChangesRequest {
        since: opt_str(obj, "since")?,
        kb,
        limit: opt_usize(obj, "limit")?.unwrap_or(500),
        git: opt_str(obj, "git")?,
    }))
}

fn opt_queue_limit(obj: &Obj, default_val: usize) -> Result<usize, FesError> {
    Ok(opt_usize(obj, "limit")?
        .map(|l| validate_queue_limit(l, true))
        .transpose()?
        .unwrap_or(default_val))
}

fn build_queue_inspect_ready(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_inspect",
        "ready",
        &[
            "action",
            "kb",
            "limit",
            "include_future_retest",
            "entry_type",
            "entry_types",
            "tag",
            "tags",
            "where",
            "exclude_prefixes",
            "leaf_only",
        ],
    )?;
    let (_, entry_types) = merge_single_and_list(obj, "entry_type", "entry_types")?;
    let (_, tags) = merge_single_and_list(obj, "tag", "tags")?;
    Ok(Request::QueueReady(QueueReadyRequest {
        kb,
        limit: opt_queue_limit(obj, 20)?,
        include_future_retest: opt_bool(obj, "include_future_retest")?.unwrap_or(false),
        entry_types,
        tags,
        where_clauses: parse_mcp_where_clauses(obj)?,
        exclude_prefixes: opt_str_list(obj, "exclude_prefixes")?,
        leaf_only: opt_bool(obj, "leaf_only")?.unwrap_or(false),
    }))
}

pub(crate) fn build_queue_act(obj: &Obj) -> Result<Request, FesError> {
    let action = req_str(obj, "action")?;
    let kb = opt_str(obj, "kb")?;
    match action.as_str() {
        "pull_next" => build_queue_pull_next(obj, kb),
        "commit" => build_queue_commit(obj, kb),
        "sync" => {
            reject_unknown_for_action(obj, "queue_act", "sync", &["action", "kb", "embed"])?;
            Ok(Request::Sync {
                kb,
                embed: opt_bool(obj, "embed")?.unwrap_or(false),
            })
        }
        "claim" => build_queue_claim(obj, kb),
        "heartbeat" => build_queue_heartbeat(obj, kb),
        "release" => {
            reject_unknown_for_action(
                obj,
                "queue_act",
                "release",
                &["action", "kb", "id", "worker_id", "force"],
            )?;
            Ok(Request::QueueRelease(QueueReleaseRequest {
                kb,
                id: req_str(obj, "id")?,
                worker_id: opt_str(obj, "worker_id")?,
                force: opt_bool(obj, "force")?.unwrap_or(false),
            }))
        }
        "submit" | "review" | "park" | "unpark" | "absorb" | "transition" => {
            build_queue_workflow_act(&action, obj, kb)
        }
        _ => Err(invalid_enum_error(
            "queue_act action",
            &action,
            VALID_QUEUE_ACT_ACTIONS,
        )),
    }
}

fn build_queue_pull_next(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "pull_next",
        &[
            "action",
            "kb",
            "worker_id",
            "run_id",
            "ttl_secs",
            "durable",
            "exclude_prefixes",
            "leaf_only",
        ],
    )?;
    let ttl_secs = opt_u64(obj, "ttl_secs")?
        .map(validate_lease_ttl_secs)
        .transpose()?;
    Ok(Request::QueuePullNext(QueuePullNextRequest {
        kb,
        worker_id: opt_str(obj, "worker_id")?,
        run_id: opt_str(obj, "run_id")?,
        ttl_secs,
        durable: opt_bool(obj, "durable")?.unwrap_or(false),
        exclude_prefixes: opt_str_list(obj, "exclude_prefixes")?,
        leaf_only: opt_bool(obj, "leaf_only")?.unwrap_or(false),
        orient_profile: None,
        budget_words: None,
    }))
}

fn build_queue_commit(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "commit",
        &["action", "kb", "id", "ids", "message", "dry_run"],
    )?;
    let single_id = opt_str(obj, "id")?;
    let has_ids = obj.get("ids").is_some_and(|v| !v.is_null());
    let ids = match (single_id, has_ids) {
        (Some(_), true) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "specify either 'id' or 'ids' for commit, not both",
            ))
        }
        (Some(id), false) => vec![id],
        (None, true) => {
            let list = opt_str_list(obj, "ids")?;
            if list.is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "argument 'ids' must not be empty",
                ));
            }
            list
        }
        (None, false) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "queue_act 'commit' requires 'ids' (or 'id')",
            ))
        }
    };
    Ok(Request::Commit(CommitRequest {
        kb,
        ids,
        message: req_str(obj, "message")?,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
    }))
}

fn build_queue_claim(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "claim",
        &[
            "action",
            "kb",
            "id",
            "worker_id",
            "run_id",
            "ttl_secs",
            "durable",
        ],
    )?;
    let ttl_secs = opt_u64(obj, "ttl_secs")?
        .map(validate_lease_ttl_secs)
        .transpose()?;
    Ok(Request::QueueClaim(QueueClaimRequest {
        kb,
        id: req_str(obj, "id")?,
        worker_id: req_str(obj, "worker_id")?,
        run_id: opt_str(obj, "run_id")?,
        ttl_secs,
        durable: opt_bool(obj, "durable")?.unwrap_or(false),
    }))
}

fn build_queue_heartbeat(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "heartbeat",
        &["action", "kb", "id", "worker_id", "ttl_secs"],
    )?;
    let ttl_secs = opt_u64(obj, "ttl_secs")?
        .map(validate_lease_ttl_secs)
        .transpose()?;
    Ok(Request::QueueHeartbeat(QueueHeartbeatRequest {
        kb,
        id: req_str(obj, "id")?,
        worker_id: req_str(obj, "worker_id")?,
        ttl_secs,
    }))
}

fn build_queue_workflow_act(
    action: &str,
    obj: &Obj,
    kb: Option<String>,
) -> Result<Request, FesError> {
    match action {
        "submit" => build_queue_submit_act(obj, kb),
        "review" => build_queue_review_act(obj, kb),
        "park" => build_queue_park_act(obj, kb),
        "unpark" => build_queue_unpark_act(obj, kb),
        "absorb" => {
            reject_unknown_for_action(
                obj,
                "queue_act",
                "absorb",
                &["action", "kb", "id", "worker_id", "note"],
            )?;
            Ok(Request::QueueAbsorb(QueueAbsorbRequest {
                kb,
                id: req_str(obj, "id")?,
                worker_id: opt_str(obj, "worker_id")?,
                note: req_str(obj, "note")?,
            }))
        }
        "transition" => build_queue_transition_act(obj, kb),
        _ => Err(invalid_enum_error(
            "queue_act action",
            action,
            VALID_QUEUE_ACT_ACTIONS,
        )),
    }
}

fn build_queue_submit_act(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "submit",
        &[
            "action",
            "kb",
            "id",
            "worker_id",
            "note",
            "reason",
            "expect_hash",
            "force",
        ],
    )?;
    let note = match opt_str(obj, "note")? {
        Some(n) => Some(n),
        None => opt_str(obj, "reason")?,
    };
    Ok(Request::QueueSubmit(QueueSubmitRequest {
        kb,
        id: req_str(obj, "id")?,
        worker_id: opt_str(obj, "worker_id")?,
        note,
        expect_hash: opt_str(obj, "expect_hash")?,
        force: opt_bool(obj, "force")?.unwrap_or(false),
    }))
}

fn build_queue_park_act(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "park",
        &[
            "action",
            "kb",
            "id",
            "worker_id",
            "awaiting",
            "retest_after",
            "expect_hash",
            "force",
        ],
    )?;
    Ok(Request::QueuePark(QueueParkRequest {
        kb,
        id: req_str(obj, "id")?,
        worker_id: opt_str(obj, "worker_id")?,
        awaiting: req_str(obj, "awaiting")?,
        retest_after: opt_str(obj, "retest_after")?,
        expect_hash: opt_str(obj, "expect_hash")?,
        force: opt_bool(obj, "force")?.unwrap_or(false),
    }))
}

fn build_queue_unpark_act(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "unpark",
        &[
            "action",
            "kb",
            "id",
            "worker_id",
            "expect_hash",
            "dry_run",
            "force",
            "answer",
            "author",
        ],
    )?;
    Ok(Request::QueueUnpark(QueueUnparkRequest {
        kb,
        id: req_str(obj, "id")?,
        worker_id: opt_str(obj, "worker_id")?,
        expect_hash: opt_str(obj, "expect_hash")?,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
        force: opt_bool(obj, "force")?.unwrap_or(false),
        answer: opt_str(obj, "answer")?,
        author: opt_str(obj, "author")?,
    }))
}

fn build_queue_transition_act(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "transition",
        &[
            "action",
            "kb",
            "id",
            "to_status",
            "worker_id",
            "reason",
            "expect_hash",
            "release_lease",
            "force",
        ],
    )?;
    Ok(Request::QueueTransition(QueueTransitionRequest {
        kb,
        id: req_str(obj, "id")?,
        to_status: req_str(obj, "to_status")?,
        worker_id: opt_str(obj, "worker_id")?,
        reason: opt_str(obj, "reason")?,
        expect_hash: opt_str(obj, "expect_hash")?,
        release_lease: opt_bool(obj, "release_lease")?.unwrap_or(true),
        force: opt_bool(obj, "force")?.unwrap_or(false),
    }))
}

fn build_queue_review_act(obj: &Obj, kb: Option<String>) -> Result<Request, FesError> {
    reject_unknown_for_action(
        obj,
        "queue_act",
        "review",
        &[
            "action",
            "kb",
            "id",
            "verdict",
            "reviewer",
            "worker_id",
            "reason",
            "note",
            "expect_hash",
            "force",
        ],
    )?;
    let verdict_raw = req_str(obj, "verdict")?;
    let verdict = parse_review_verdict(&verdict_raw)?;
    let reviewer = match opt_str(obj, "reviewer")? {
        Some(r) => Some(r),
        None => opt_str(obj, "worker_id")?,
    };
    let reason = match opt_str(obj, "reason")? {
        Some(r) => Some(r),
        None => opt_str(obj, "note")?,
    };
    Ok(Request::QueueReview(QueueReviewRequest {
        kb,
        id: req_str(obj, "id")?,
        verdict,
        reviewer,
        reason,
        expect_hash: opt_str(obj, "expect_hash")?,
        force: opt_bool(obj, "force")?.unwrap_or(false),
    }))
}
