//! The events the daemon broadcasts after a request changes something: the event name for each
//! kind of request, the KBs a subscriber must be able to read to receive it, and its payload.

use crate::daemon::limits::SseSubscription;
use crate::daemon::replay::{
    resolve_replay_with_log, ReplayCursor, ReplayPlan, MAX_LOG_REPLAY_FRAMES,
};
use crate::daemon::{watch, watch_leases, DaemonState};
use fes2_engine::{change_op, is_read_only_request, request_touches_leases, EngineSession};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request, WriteOutcome};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct DaemonEvent {
    pub seq: u64,
    /// First change-log sequence number covered by this event (equal to `seq` for single-row
    /// changes, or the first row for a multi-file `fs.synced` or multi-KB `commit.created`).
    pub covers_from_seq: u64,
    pub name: &'static str,
    pub kb: Option<String>,
    pub required_kbs: Vec<String>,
    pub id: Option<String>,
    pub actor: Option<String>,
    pub changed_layers: Vec<String>,
    pub payload: Value,
}

impl DaemonEvent {
    pub fn for_kb(name: &'static str, kb: String, payload: Value) -> Self {
        Self {
            seq: 0,
            covers_from_seq: 0,
            name,
            kb: Some(kb.clone()),
            required_kbs: vec![kb],
            id: None,
            actor: None,
            changed_layers: Vec::new(),
            payload,
        }
    }

    pub fn for_kbs(name: &'static str, kbs: Vec<String>, payload: Value) -> Self {
        let kb = if kbs.len() == 1 {
            kbs.first().cloned()
        } else {
            None
        };
        Self {
            seq: 0,
            covers_from_seq: 0,
            name,
            kb,
            required_kbs: kbs,
            id: None,
            actor: None,
            changed_layers: Vec::new(),
            payload,
        }
    }

    pub fn with_seq(mut self, seq: u64) -> Self {
        self.seq = seq;
        self.covers_from_seq = seq;
        self
    }

    pub fn with_seq_span(mut self, first: u64, last: u64) -> Self {
        self.seq = last;
        self.covers_from_seq = first.min(last);
        self
    }

    pub fn with_id(mut self, id: Option<String>) -> Self {
        self.id = id;
        self
    }

    pub fn with_actor(mut self, actor: impl Into<String>) -> Self {
        self.actor = Some(actor.into());
        self
    }

    pub fn with_changed_layers(mut self, layers: Vec<String>) -> Self {
        self.changed_layers = layers;
        self
    }
}

fn outcome_kb(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Write(w) => Some(w.kb.clone()),
        Outcome::Meta(m) => Some(m.kb.clone()),
        Outcome::Lease(l) => Some(l.kb.clone()),
        Outcome::QueueReview(r) => Some(r.kb.clone()),
        Outcome::QueuePullNext(p) => p.lease.as_ref().map(|l| l.kb.clone()),
        Outcome::Orient(o) => o.focal_entry.as_ref().map(|f| f.kb.clone()),
        Outcome::ArtifactAttach(a) => Some(a.kb.clone()),
        Outcome::Init(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => None,
    }
}

fn outcome_entry_id(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Write(w) => Some(w.id.clone()),
        Outcome::Meta(m) => Some(m.id.clone()),
        Outcome::Lease(l) => Some(l.id.clone()),
        Outcome::QueueReview(r) => Some(r.id.clone()),
        Outcome::QueuePullNext(p) => p.lease.as_ref().map(|l| l.id.clone()),
        Outcome::Orient(o) => o.focal_entry.as_ref().map(|f| f.id.clone()),
        Outcome::Init(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => None,
    }
}

fn outcome_changed_layers(outcome: &Outcome) -> Vec<String> {
    match outcome {
        Outcome::Write(w) => w.changed_layers.clone(),
        Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => Vec::new(),
    }
}

fn sanitized_event_payload(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Meta(meta) => {
            let mut safe = meta.clone();
            // Redact caller-scoped cross-KB epistemic references before broadcasting
            // an event whose authz gate only checks the focal entry's KB.
            safe.epistemic.supported_by.clear();
            safe.epistemic.contradicted_by.clear();
            safe.epistemic.compromised_premises.clear();
            serde_json::to_value(Outcome::Meta(safe)).unwrap_or(Value::Null)
        }
        Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => serde_json::to_value(outcome).unwrap_or(Value::Null),
    }
}

/// A move reports links it changed, or could not change, in other KBs. The event's authz gate
/// only checks the moved entry's KB, so those are left out.
fn moved_event_payload(write: &WriteOutcome) -> Value {
    let mut safe = write.clone();
    safe.link_rewrites.retain(|rw| rw.kb == write.kb);
    safe.warnings.clear();
    serde_json::to_value(Outcome::Write(safe)).unwrap_or(Value::Null)
}

fn make_lease_event(kb: String, id: String, payload: Value) -> DaemonEvent {
    DaemonEvent::for_kb("lease.changed", kb, payload).with_id(Some(id))
}

fn build_lease_outcome_event(l: &fes2_model::LeaseOutcome) -> DaemonEvent {
    let worker_id = l.lease.as_ref().map(|rec| rec.worker_id.clone());
    make_lease_event(
        l.kb.clone(),
        l.id.clone(),
        serde_json::json!({
            "library": l.library,
            "kb": l.kb,
            "id": l.id,
            "action": l.action,
            "lease": l.lease,
            "worker_id": worker_id,
        }),
    )
}

fn build_pull_next_lease_event(p: &fes2_model::QueuePullNextOutcome) -> Option<DaemonEvent> {
    let lease = p.lease.as_ref()?;
    Some(make_lease_event(
        lease.kb.clone(),
        lease.id.clone(),
        serde_json::json!({
            "library": p.library,
            "kb": lease.kb,
            "id": lease.id,
            "action": "claimed",
            "claimed": true,
            "item": p.item,
            "lease": lease,
            "worker_id": lease.worker_id,
        }),
    ))
}

fn build_review_lease_event(r: &fes2_model::QueueReviewOutcome) -> DaemonEvent {
    let worker_id = r.lease.as_ref().map(|rec| rec.worker_id.clone());
    make_lease_event(
        r.kb.clone(),
        r.id.clone(),
        serde_json::json!({
            "library": r.library,
            "kb": r.kb,
            "id": r.id,
            "action": format!("review:{}", r.verdict.as_str()),
            "lease": r.lease,
            "worker_id": worker_id,
            "verdict": r.verdict,
            "from_status": r.from_status,
            "to_status": r.to_status,
            "review_id": r.review_id,
        }),
    )
}

fn build_orient_lease_event(oo: &fes2_model::OrientOutcome) -> Option<DaemonEvent> {
    let lease = oo.lease.as_ref()?;
    Some(make_lease_event(
        lease.kb.clone(),
        lease.id.clone(),
        serde_json::json!({
            "library": oo.library,
            "kb": lease.kb,
            "id": lease.id,
            "action": "claim",
            "lease": lease,
            "worker_id": lease.worker_id,
        }),
    ))
}

fn lease_changed_event(outcome: &Outcome) -> Option<DaemonEvent> {
    match outcome {
        Outcome::Lease(l) => Some(build_lease_outcome_event(l)),
        Outcome::QueuePullNext(p) if p.claimed => build_pull_next_lease_event(p),
        Outcome::QueueReview(r) => Some(build_review_lease_event(r)),
        Outcome::Orient(oo) => build_orient_lease_event(oo),
        Outcome::Init(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => None,
    }
}

/// The event for the change `req` made. [`change_op`] names it, the same name the change log
/// records, so the stream and `fes changes` always agree on what happened.
pub fn event_for_request(req: &Request, outcome: &Outcome) -> Option<DaemonEvent> {
    match change_op(req, outcome)? {
        "lease.changed" => lease_changed_event(outcome),
        "commit.created" => {
            let Outcome::Commit(co) = outcome else {
                return None;
            };
            Some(DaemonEvent::for_kbs(
                "commit.created",
                co.committed_kbs.clone(),
                sanitized_event_payload(outcome),
            ))
        }
        name => outcome_kb(outcome).map(|kb| {
            let payload = if let (Outcome::Write(write), "entry.moved") = (outcome, name) {
                moved_event_payload(write)
            } else {
                sanitized_event_payload(outcome)
            };
            DaemonEvent::for_kb(name, kb, payload)
                .with_id(outcome_entry_id(outcome))
                .with_changed_layers(outcome_changed_layers(outcome))
        }),
    }
}

fn record_event_change(session: &EngineSession, event: &DaemonEvent) -> Option<(u64, u64)> {
    let actor = event.actor.as_deref().unwrap_or("local");
    let mut span: Option<(u64, u64)> = None;
    for kb in &event.required_kbs {
        if let Ok(Some(seq)) =
            session.record_change(kb, event.id.as_deref(), None, event.name, actor)
        {
            span = Some(match span {
                Some((first, _)) => (first, seq),
                None => (seq, seq),
            });
        }
    }
    span
}

/// Runs `request` against `state`, committing its change-log row and broadcasting both any
/// external disk changes discovered during pre-sync and the request's own event while holding
/// `state.session`, so live events leave in strict change-log `seq` order.
pub(crate) fn execute_and_broadcast_state(
    state: &DaemonState,
    principal: &Principal,
    request: Request,
) -> Result<Outcome, FesError> {
    if is_read_only_request(&request) {
        return state.read_session.execute_as(principal, request);
    }
    let req_snapshot = request.clone();
    let touches_leases = request_touches_leases(&req_snapshot);
    let mut session = state
        .session
        .lock()
        .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
    let found_on_disk = session.sync_for_request_per_kb(principal, &request)?;
    watch::broadcast_external_changes_locked(state, &session, found_on_disk);
    if touches_leases {
        watch_leases::diff_and_broadcast_leases_locked(state, &session);
    }
    let (outcome, change_span) = session.execute_as_with_seq(principal, request)?;
    if let Some(event) = event_for_request(&req_snapshot, &outcome) {
        let event = event.with_actor(principal.actor.clone());
        let span = change_span.or_else(|| record_event_change(&session, &event));
        let event = match span {
            Some((first, last)) => event.with_seq_span(first, last),
            None => event,
        };
        state.broadcast(event);
    }
    if touches_leases {
        watch_leases::refresh_lease_snapshot_locked(state, &session);
    }
    Ok(outcome)
}

/// Registers a live subscriber and resolves any missed events from the in-memory ring plus the
/// SQLite change log when the ring no longer holds the cursor.
pub(crate) fn subscribe_with_log_replay(
    state: &DaemonState,
    principal: Principal,
    kb_filter: Option<String>,
    since: Option<ReplayCursor>,
) -> Option<SseSubscription> {
    let since_seq = since.as_ref().map(ReplayCursor::seq);
    let pending = state.concurrency.try_register_subscriber(
        state.authorizer.as_ref(),
        principal.clone(),
        kb_filter.clone(),
        since_seq,
    )?;
    let (replay, initial_seq) = match (since, pending.ring) {
        (Some(cursor), Some(ring)) => {
            let plan = match state.read_session.replay_changes_after(
                &principal,
                kb_filter.as_deref(),
                cursor.seq(),
                MAX_LOG_REPLAY_FRAMES,
            ) {
                Ok(log_page) => resolve_replay_with_log(ring, log_page, &cursor),
                Err(_) => ring.plan,
            };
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

#[cfg(test)]
mod tests {
    use super::event_for_request;
    use fes2_model::{
        EpistemicState, LinkRewriteRecord, MoveRequest, Outcome, QueueUnparkRequest, Request,
        WriteOutcome,
    };

    #[test]
    fn a_move_event_does_not_name_other_kbs() -> Result<(), String> {
        let Outcome::Write(mut write) = sample_write(true, false) else {
            return Err("expected Write".to_owned());
        };
        for kb in ["kb", "secret"] {
            write.link_rewrites.push(LinkRewriteRecord {
                kb: kb.to_owned(),
                path: format!("{kb}-ref.md"),
                line: 1,
                from: "old".to_owned(),
                to: "new".to_owned(),
            });
        }
        write.warnings.push("left a link in secret:x.md".to_owned());
        let req = Request::Move(MoveRequest {
            kb: None,
            id: "t-1".to_owned(),
            new_rel_path: "tasks/t-1.md".to_owned(),
            expect_hash: None,
            dry_run: false,
            force: true,
        });
        let event = event_for_request(&req, &Outcome::Write(write)).ok_or("no event")?;
        let text = event.payload.to_string();
        assert!(
            text.contains("kb-ref.md") && !text.contains("secret"),
            "{text}"
        );
        Ok(())
    }

    fn sample_write(changed: bool, dry_run: bool) -> Outcome {
        Outcome::Write(WriteOutcome {
            library: "lib".to_owned(),
            entry_ref: "kb:t-1".to_owned(),
            kb: "kb".to_owned(),
            id: "t-1".to_owned(),
            path: "tasks/t-1.md".to_owned(),
            content_hash: "blake3:abc".to_owned(),
            body_hash: String::new(),
            frontmatter_hash: String::new(),
            changed_layers: Vec::new(),
            changed,
            dry_run,
            diff: None,
            epistemic_state: EpistemicState::Unverified,
            warnings: Vec::new(),
            link_rewrites: Vec::new(),
        })
    }

    #[test]
    fn queue_unpark_event_suppresses_noop_and_dry_run() {
        let live_req = Request::QueueUnpark(QueueUnparkRequest {
            kb: Some("kb".to_owned()),
            id: "t-1".to_owned(),
            worker_id: None,
            expect_hash: None,
            dry_run: false,
            force: false,
            answer: None,
            author: None,
        });
        let ev = event_for_request(&live_req, &sample_write(true, false));
        assert_eq!(ev.map(|e| e.name), Some("entry.patched"));
        assert!(event_for_request(&live_req, &sample_write(false, false)).is_none());

        let dry_req = Request::QueueUnpark(QueueUnparkRequest {
            kb: Some("kb".to_owned()),
            id: "t-1".to_owned(),
            worker_id: None,
            expect_hash: None,
            dry_run: true,
            force: false,
            answer: None,
            author: None,
        });
        assert!(event_for_request(&dry_req, &sample_write(true, true)).is_none());
    }
}
