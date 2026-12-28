//! Turns a `fes queue` subcommand into its engine request: the read-only views, the lease
//! operations (pull, claim, heartbeat, release, transition) and the workflow steps (submit,
//! review, park, unpark, absorb).

use crate::cli::convert::resolve_actor;
use crate::cli::queue_args::QueueSubcommand;
use fes2_model::{
    ErrorCode, FesError, QueueAbsorbRequest, QueueAsksRequest, QueueBoardRequest,
    QueueCheckReadyRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueOldestRequest,
    QueueParkRequest, QueuePullNextRequest, QueuePulseRequest, QueueReadyRequest,
    QueueReleaseRequest, QueueRetestDueRequest, QueueReviewQueueRequest, QueueReviewRequest,
    QueueSubmitRequest, QueueTransitionRequest, QueueUnparkRequest, Request, ReviewVerdict,
    WhereClause,
};

pub(crate) fn queue_subcommand_to_request(sub: QueueSubcommand) -> Result<Request, FesError> {
    match sub {
        QueueSubcommand::Board { .. }
        | QueueSubcommand::Ready { .. }
        | QueueSubcommand::CheckReady { .. }
        | QueueSubcommand::ReviewQueue { .. }
        | QueueSubcommand::Oldest { .. }
        | QueueSubcommand::RetestDue { .. }
        | QueueSubcommand::Asks { .. }
        | QueueSubcommand::Pulse { .. } => queue_inspect_to_request(sub),
        QueueSubcommand::PullNext { .. }
        | QueueSubcommand::Claim { .. }
        | QueueSubcommand::Heartbeat { .. }
        | QueueSubcommand::Release { .. }
        | QueueSubcommand::Transition { .. } => queue_lease_to_request(sub),
        QueueSubcommand::Submit { .. }
        | QueueSubcommand::Review { .. }
        | QueueSubcommand::Park { .. }
        | QueueSubcommand::Unpark { .. }
        | QueueSubcommand::Absorb { .. } => queue_workflow_to_request(sub),
    }
}

fn validate_non_empty_prefixes(items: Vec<String>) -> Result<Vec<String>, FesError> {
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "--exclude-prefix requires a non-empty prefix",
            ));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn clean_non_empty(items: Vec<String>) -> Vec<String> {
    items
        .into_iter()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

fn queue_inspect_to_request(sub: QueueSubcommand) -> Result<Request, FesError> {
    match sub {
        QueueSubcommand::Board {
            kb,
            limit,
            lane,
            summary,
            include_settled,
        } => Ok(Request::QueueBoard(QueueBoardRequest {
            kb,
            limit: Some(limit),
            lane,
            summary,
            include_settled,
        })),
        QueueSubcommand::Ready {
            kb,
            entry_types,
            tags,
            where_clauses,
            limit,
            include_future_retest,
            exclude_prefixes,
            leaf_only,
        } => {
            let mut parsed_where = Vec::with_capacity(where_clauses.len());
            for raw in &where_clauses {
                parsed_where.push(WhereClause::parse_expr(raw)?);
            }
            Ok(Request::QueueReady(QueueReadyRequest {
                kb,
                limit,
                include_future_retest,
                entry_types: clean_non_empty(entry_types),
                tags: clean_non_empty(tags),
                where_clauses: parsed_where,
                exclude_prefixes: validate_non_empty_prefixes(exclude_prefixes)?,
                leaf_only,
            }))
        }
        QueueSubcommand::CheckReady { id, kb } => {
            Ok(Request::QueueCheckReady(QueueCheckReadyRequest { kb, id }))
        }
        QueueSubcommand::ReviewQueue { kb, limit } => {
            Ok(Request::QueueReviewQueue(QueueReviewQueueRequest {
                kb,
                limit,
            }))
        }
        QueueSubcommand::Oldest { kb, limit } => {
            Ok(Request::QueueOldest(QueueOldestRequest { kb, limit }))
        }
        QueueSubcommand::RetestDue { kb, undated, limit } => {
            Ok(Request::QueueRetestDue(QueueRetestDueRequest {
                kb,
                undated,
                limit,
            }))
        }
        QueueSubcommand::Asks {
            kb,
            for_actor,
            kind,
            limit,
        } => Ok(Request::QueueAsks(QueueAsksRequest {
            kb,
            for_actor,
            kind,
            limit,
        })),
        QueueSubcommand::Pulse { kb, since, limit } => {
            let since_dt = match since {
                Some(raw) => Some(QueuePulseRequest::parse_since(&raw)?),
                None => None,
            };
            Ok(Request::QueuePulse(QueuePulseRequest {
                kb,
                since: since_dt,
                limit,
            }))
        }
        QueueSubcommand::PullNext { .. }
        | QueueSubcommand::Claim { .. }
        | QueueSubcommand::Heartbeat { .. }
        | QueueSubcommand::Release { .. }
        | QueueSubcommand::Submit { .. }
        | QueueSubcommand::Review { .. }
        | QueueSubcommand::Park { .. }
        | QueueSubcommand::Unpark { .. }
        | QueueSubcommand::Absorb { .. }
        | QueueSubcommand::Transition { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected action subcommand",
        )),
    }
}

fn queue_lease_to_request(sub: QueueSubcommand) -> Result<Request, FesError> {
    match sub {
        QueueSubcommand::PullNext {
            kb,
            worker,
            run_id,
            ttl_secs,
            durable,
            exclude_prefixes,
            leaf_only,
            orient_profile,
            budget_words,
        } => Ok(Request::QueuePullNext(QueuePullNextRequest {
            kb,
            worker_id: Some(resolve_actor(worker)),
            run_id,
            ttl_secs,
            durable,
            exclude_prefixes: validate_non_empty_prefixes(exclude_prefixes)?,
            leaf_only,
            orient_profile,
            budget_words,
        })),
        QueueSubcommand::Claim {
            id,
            kb,
            worker,
            run_id,
            ttl_secs,
            durable,
        } => Ok(Request::QueueClaim(QueueClaimRequest {
            kb,
            id,
            worker_id: resolve_actor(worker),
            run_id,
            ttl_secs,
            durable,
        })),
        QueueSubcommand::Heartbeat {
            id,
            kb,
            worker,
            ttl_secs,
        } => Ok(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb,
            id,
            worker_id: resolve_actor(worker),
            ttl_secs,
        })),
        QueueSubcommand::Release {
            id,
            kb,
            worker,
            force,
        } => Ok(Request::QueueRelease(QueueReleaseRequest {
            kb,
            id,
            worker_id: worker,
            force,
        })),
        QueueSubcommand::Transition {
            id,
            to_status,
            to,
            kb,
            worker,
            reason,
            expect_hash,
            keep_lease,
            force,
        } => {
            let resolved_to = resolve_transition_target(to_status, to)?;
            Ok(Request::QueueTransition(QueueTransitionRequest {
                kb,
                id,
                to_status: resolved_to,
                worker_id: worker,
                reason,
                expect_hash,
                release_lease: !keep_lease,
                force,
            }))
        }
        QueueSubcommand::Board { .. }
        | QueueSubcommand::Ready { .. }
        | QueueSubcommand::CheckReady { .. }
        | QueueSubcommand::ReviewQueue { .. }
        | QueueSubcommand::Oldest { .. }
        | QueueSubcommand::RetestDue { .. }
        | QueueSubcommand::Asks { .. }
        | QueueSubcommand::Pulse { .. }
        | QueueSubcommand::Submit { .. }
        | QueueSubcommand::Review { .. }
        | QueueSubcommand::Park { .. }
        | QueueSubcommand::Unpark { .. }
        | QueueSubcommand::Absorb { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected non-lease subcommand",
        )),
    }
}

fn resolve_transition_target(
    positional: Option<String>,
    flag: Option<String>,
) -> Result<String, FesError> {
    let resolved = match (positional, flag) {
        (None, None) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "queue transition requires target status (<TO_STATUS> or --to <STATE>)",
            ));
        }
        (Some(pos), Some(opt)) => {
            if pos.trim() != opt.trim() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "conflicting target statuses '{pos}' and '--to {opt}'; specify only one"
                    ),
                ));
            }
            pos
        }
        (Some(s), None) | (None, Some(s)) => s,
    };
    let trimmed = resolved.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue transition target status cannot be empty",
        ));
    }
    Ok(trimmed.to_owned())
}

fn parse_review_verdict_flags(
    approve: bool,
    request_changes: bool,
) -> Result<ReviewVerdict, FesError> {
    match (approve, request_changes) {
        (true, false) => Ok(ReviewVerdict::Approved),
        (false, true) => Ok(ReviewVerdict::ChangesRequested),
        (false, false) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "queue review requires either --approve or --request-changes",
        )),
        (true, true) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "specify either --approve or --request-changes, not both",
        )),
    }
}

fn queue_workflow_to_request(sub: QueueSubcommand) -> Result<Request, FesError> {
    match sub {
        QueueSubcommand::Submit {
            id,
            kb,
            worker,
            note,
            reason,
            expect_hash,
            force,
        } => Ok(Request::QueueSubmit(QueueSubmitRequest {
            kb,
            id,
            worker_id: worker,
            note: note.or(reason),
            expect_hash,
            force,
        })),
        QueueSubcommand::Review {
            id,
            kb,
            approve,
            request_changes,
            reviewer,
            reason,
            expect_hash,
            force,
        } => Ok(Request::QueueReview(QueueReviewRequest {
            kb,
            id,
            verdict: parse_review_verdict_flags(approve, request_changes)?,
            reviewer: Some(resolve_actor(reviewer)),
            reason,
            expect_hash,
            force,
        })),
        QueueSubcommand::Park {
            id,
            kb,
            worker,
            awaiting,
            retest_after,
            expect_hash,
            force,
        } => Ok(Request::QueuePark(QueueParkRequest {
            kb,
            id,
            worker_id: worker,
            awaiting,
            retest_after,
            expect_hash,
            force,
        })),
        QueueSubcommand::Unpark {
            id,
            kb,
            worker,
            expect_hash,
            dry_run,
            force,
            answer,
            author,
        } => Ok(Request::QueueUnpark(QueueUnparkRequest {
            kb,
            id,
            worker_id: worker,
            expect_hash,
            dry_run,
            force,
            answer,
            author,
        })),
        QueueSubcommand::Absorb {
            id,
            kb,
            worker,
            note,
        } => Ok(Request::QueueAbsorb(QueueAbsorbRequest {
            kb,
            id,
            worker_id: Some(resolve_actor(worker)),
            note,
        })),
        QueueSubcommand::Board { .. }
        | QueueSubcommand::Ready { .. }
        | QueueSubcommand::CheckReady { .. }
        | QueueSubcommand::ReviewQueue { .. }
        | QueueSubcommand::Oldest { .. }
        | QueueSubcommand::RetestDue { .. }
        | QueueSubcommand::Asks { .. }
        | QueueSubcommand::Pulse { .. }
        | QueueSubcommand::PullNext { .. }
        | QueueSubcommand::Claim { .. }
        | QueueSubcommand::Heartbeat { .. }
        | QueueSubcommand::Release { .. }
        | QueueSubcommand::Transition { .. } => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "unexpected non-workflow subcommand",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::queue_subcommand_to_request;
    use crate::cli::queue_args::QueueSubcommand;
    use fes2_model::{ErrorCode, Request, ReviewVerdict};

    #[test]
    fn cli_queue_pulse_since_date_and_review_force_translate_cleanly() {
        let req = queue_subcommand_to_request(QueueSubcommand::Pulse {
            kb: None,
            since: Some("2026-12-17".to_owned()),
            limit: 10,
        });
        assert!(matches!(req, Ok(Request::QueuePulse(p)) if p.since.is_some()));

        let bad = queue_subcommand_to_request(QueueSubcommand::Pulse {
            kb: None,
            since: Some("not-a-date".to_owned()),
            limit: 10,
        });
        assert!(
            matches!(bad, Err(e) if e.code == ErrorCode::InvalidArgument && e.message.contains("2026-12-17"))
        );

        let rev = queue_subcommand_to_request(QueueSubcommand::Review {
            id: "t-1".to_owned(),
            kb: None,
            approve: true,
            request_changes: false,
            reviewer: Some("dev-1".to_owned()),
            reason: None,
            expect_hash: None,
            force: true,
        });
        assert!(matches!(
            rev,
            Ok(Request::QueueReview(r)) if r.verdict == ReviewVerdict::Approved && r.force
        ));

        let ready_fut = queue_subcommand_to_request(QueueSubcommand::Ready {
            kb: Some("proj".to_owned()),
            entry_types: vec!["task".to_owned()],
            tags: vec!["urgent".to_owned()],
            where_clauses: vec!["priority=high".to_owned()],
            limit: 15,
            include_future_retest: true,
            exclude_prefixes: vec!["epic-".to_owned()],
            leaf_only: true,
        });
        assert!(matches!(
            ready_fut,
            Ok(Request::QueueReady(r))
                if r.include_future_retest
                    && r.limit == 15
                    && r.entry_types == vec!["task".to_owned()]
                    && r.tags == vec!["urgent".to_owned()]
                    && r.where_clauses.len() == 1
                    && r.exclude_prefixes == vec!["epic-".to_owned()]
                    && r.leaf_only
        ));
    }
}
