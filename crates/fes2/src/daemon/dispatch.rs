//! Runs requests and subscriptions against the daemon's state so that the event stream and the
//! change log stay one sequence.
//!
//! Every event is broadcast while `state.session` is held, right after its log row is written. A
//! resuming subscriber takes the same lock while it registers and reads the log, so no row it reads
//! is about to be broadcast by a request. The one kind of row broadcast later, another process's
//! lease change, is announced first.

use crate::daemon::events::{event_for_request, DaemonEvent};
use crate::daemon::limits::SseSubscription;
use crate::daemon::replay::{plan_replay, ReplayCursor, ReplayPlan, MAX_LOG_REPLAY_FRAMES};
use crate::daemon::watch_leases::{self, Unlogged};
use crate::daemon::{watch, DaemonState};
use fes2_engine::{is_read_only_request, request_touches_leases, EngineSession};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request};
use std::sync::PoisonError;

fn record_event_change(session: &EngineSession, event: &DaemonEvent) -> Option<(u64, u64)> {
    let actor = event.actor.as_deref().unwrap_or("local");
    session
        .record_change_in_kbs(
            &event.required_kbs,
            event.id.as_deref(),
            None,
            event.name,
            actor,
        )
        .ok()
        .flatten()
}

/// Runs `request` against `state` and broadcasts, in change-log order, what other processes
/// changed before it, then the request's own event, then a lease change that event does not
/// report.
pub(crate) fn execute_and_broadcast_state(
    state: &DaemonState,
    principal: &Principal,
    request: Request,
) -> Result<Outcome, FesError> {
    if is_read_only_request(&request) {
        return state.read_session.execute_as(principal, request);
    }
    let req_snapshot = request.clone();
    let mut session = state
        .session
        .lock()
        .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
    watch_leases::diff_and_broadcast_leases_locked(state, &session, Unlogged::LeaveForWatcher);
    let found_on_disk = session.sync_for_request_per_kb(principal, &request)?;
    watch::broadcast_external_changes_locked(state, &session, found_on_disk);
    let (outcome, change_span) = session.execute_as_with_seq(principal, request)?;
    if let Some(event) = event_for_request(&req_snapshot, &outcome) {
        let event = event.with_actor(principal.actor.clone());
        let event = match change_span.or_else(|| record_event_change(&session, &event)) {
            Some((first, last)) => event.with_seq_span(first, last),
            None => event,
        };
        state.broadcast(event.clone());
        if request_touches_leases(&req_snapshot) {
            watch_leases::settle_request_lease_locked(state, &session, &event);
        }
    }
    Ok(outcome)
}

/// Registers a live subscriber and works out what it missed since `since`.
pub(crate) fn subscribe_with_log_replay(
    state: &DaemonState,
    principal: Principal,
    kb_filter: Option<String>,
    since: Option<ReplayCursor>,
) -> Option<SseSubscription> {
    // See the module comment. A poisoned lock still excludes writers, which all refuse to run.
    let _no_broadcasts = since.as_ref().map(|_| {
        let session = state.session.lock().unwrap_or_else(PoisonError::into_inner);
        watch_leases::diff_and_broadcast_leases_locked(state, &session, Unlogged::LeaveForWatcher);
        session
    });
    let pending = state.concurrency.try_register_subscriber(
        state.authorizer.as_ref(),
        principal.clone(),
        kb_filter.clone(),
        since.as_ref().map(ReplayCursor::seq),
    )?;
    let (replay, initial_seq) = match (since, pending.ring) {
        (Some(cursor), Some(ring)) => {
            let plan = plan_replay(ring, &cursor, |after| {
                state.read_session.replay_changes_after(
                    &principal,
                    kb_filter.as_deref(),
                    after,
                    MAX_LOG_REPLAY_FRAMES,
                )
            });
            (plan, cursor.seq())
        }
        _ => (ReplayPlan::UpToDate, 0),
    };
    Some(SseSubscription {
        replay,
        initial_seq,
        rx: pending.rx,
        _permit: pending.permit,
    })
}
