use fes2_model::{Outcome, Request};
use serde_json::Value;

pub fn event_for_request(
    req: &Request,
    outcome: &Outcome,
) -> Option<(&'static str, Option<String>, Value)> {
    let payload = || serde_json::to_value(outcome).unwrap_or(Value::Null);
    let outcome_kb = || match outcome {
        Outcome::Write(w) => Some(w.kb.clone()),
        Outcome::Meta(m) => Some(m.kb.clone()),
        Outcome::Lease(l) => Some(l.kb.clone()),
        Outcome::QueueReview(r) => Some(r.kb.clone()),
        Outcome::QueuePullNext(p) => p.lease.as_ref().map(|l| l.kb.clone()),
        Outcome::Orient(o) => o.focal_entry.as_ref().map(|f| f.kb.clone()),
        Outcome::Init(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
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
        | Outcome::Migrate(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => None,
    };
    match req {
        Request::Create(c) if !c.dry_run => Some(("entry.created", outcome_kb(), payload())),
        Request::Patch(p) if !p.dry_run => Some(("entry.patched", outcome_kb(), payload())),
        Request::Move(_) => Some(("entry.moved", outcome_kb(), payload())),
        Request::Delete(d) if !d.dry_run => Some(("entry.deleted", outcome_kb(), payload())),
        Request::MetaAppend(_) => Some(("meta.appended", outcome_kb(), payload())),
        Request::MetaResolve(_) => Some(("meta.resolved", outcome_kb(), payload())),
        Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueTransition(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_) => Some(("lease.changed", outcome_kb(), payload())),
        Request::QueuePullNext(_) => {
            if matches!(outcome, Outcome::QueuePullNext(p) if p.claimed) {
                Some(("lease.changed", outcome_kb(), payload()))
            } else {
                None
            }
        }
        Request::QueuePark(_) => Some(("entry.patched", outcome_kb(), payload())),
        Request::QueueAbsorb(_) => Some(("meta.appended", outcome_kb(), payload())),
        Request::QueueRelease(_) => {
            if matches!(outcome, Outcome::Lease(l) if l.action == "noop") {
                None
            } else {
                Some(("lease.changed", outcome_kb(), payload()))
            }
        }
        Request::Orient(o) if o.claim_worker.is_some() => {
            Some(("lease.changed", outcome_kb(), payload()))
        }
        Request::Commit(c) if !c.dry_run => Some(("commit.created", c.kb.clone(), payload())),
        Request::Init(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Delete(_)
        | Request::MetaList(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::Feedback(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::Migrate(_)
        | Request::Sync { .. }
        | Request::Health => None,
    }
}
