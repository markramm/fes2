use fes2_model::{Outcome, Request};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct DaemonEvent {
    pub name: &'static str,
    pub kb: Option<String>,
    pub required_kbs: Vec<String>,
    pub payload: Value,
}

impl DaemonEvent {
    pub fn for_kb(name: &'static str, kb: String, payload: Value) -> Self {
        Self {
            name,
            kb: Some(kb.clone()),
            required_kbs: vec![kb],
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
            name,
            kb,
            required_kbs: kbs,
            payload,
        }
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
        | Outcome::Sync(_)
        | Outcome::Health(_) => None,
    }
}

pub fn event_for_request(req: &Request, outcome: &Outcome) -> Option<DaemonEvent> {
    let payload = || serde_json::to_value(outcome).unwrap_or(Value::Null);
    let single =
        |name: &'static str| outcome_kb(outcome).map(|kb| DaemonEvent::for_kb(name, kb, payload()));
    match req {
        Request::Create(c) if !c.dry_run => single("entry.created"),
        Request::Patch(p) if !p.dry_run => single("entry.patched"),
        Request::Move(_) => single("entry.moved"),
        Request::Delete(d) if !d.dry_run => single("entry.deleted"),
        Request::MetaAppend(_) => single("meta.appended"),
        Request::MetaResolve(_) => single("meta.resolved"),
        Request::ArtifactAttach(_) => single("artifact.attached"),
        Request::ArtifactAttachLayer(_) => single("artifact.layer_attached"),
        Request::ArtifactIngestProviso(_) => single("artifact.ingested"),
        Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueTransition(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_) => single("lease.changed"),
        Request::QueuePullNext(_) => {
            if matches!(outcome, Outcome::QueuePullNext(p) if p.claimed) {
                single("lease.changed")
            } else {
                None
            }
        }
        Request::QueuePark(_) => single("entry.patched"),
        Request::QueueAbsorb(_) => single("meta.appended"),
        Request::QueueRelease(_) => {
            if matches!(outcome, Outcome::Lease(l) if l.action == "noop") {
                None
            } else {
                single("lease.changed")
            }
        }
        Request::Orient(o) if o.claim_worker.is_some() => single("lease.changed"),
        Request::Commit(c) if !c.dry_run => {
            if let Outcome::Commit(co) = outcome {
                if co.commit_sha.is_some() {
                    return Some(DaemonEvent::for_kbs(
                        "commit.created",
                        co.committed_kbs.clone(),
                        payload(),
                    ));
                }
            }
            None
        }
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
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Migrate(_)
        | Request::Sync { .. }
        | Request::Health => None,
    }
}
