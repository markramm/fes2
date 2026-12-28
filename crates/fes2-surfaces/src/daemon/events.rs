//! The events the daemon broadcasts after a request changes something: the event name for each
//! kind of request, the KBs a subscriber must be able to read to receive it, and its payload.

use fes2_model::{Outcome, Request};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct DaemonEvent {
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
            name,
            kb,
            required_kbs: kbs,
            id: None,
            actor: None,
            changed_layers: Vec::new(),
            payload,
        }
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

pub fn event_for_request(req: &Request, outcome: &Outcome) -> Option<DaemonEvent> {
    let payload = || sanitized_event_payload(outcome);
    let single = |name: &'static str| {
        outcome_kb(outcome).map(|kb| {
            DaemonEvent::for_kb(name, kb, payload())
                .with_id(outcome_entry_id(outcome))
                .with_changed_layers(outcome_changed_layers(outcome))
        })
    };
    match req {
        Request::Create(c) if !c.dry_run => single("entry.created"),
        Request::Patch(p) if !p.dry_run => single("entry.patched"),
        Request::Move(m) if !m.dry_run => single("entry.moved"),
        Request::Delete(d) if !d.dry_run => single("entry.deleted"),
        Request::MetaAppend(_) | Request::MetaIngestProviso(_) => single("meta.appended"),
        Request::MetaResolve(_) => single("meta.resolved"),
        Request::ArtifactAttach(_) => single("artifact.attached"),
        Request::ArtifactAttachLayer(_) => single("artifact.layer_attached"),
        Request::ArtifactIngestProviso(_) => single("artifact.ingested"),
        Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueTransition(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePullNext(_) => lease_changed_event(outcome),
        Request::QueuePark(_) => single("entry.patched"),
        Request::QueueUnpark(u) if !u.dry_run => {
            if matches!(outcome, Outcome::Write(w) if w.changed) {
                single("entry.patched")
            } else {
                None
            }
        }
        Request::QueueAbsorb(_) => single("meta.appended"),
        Request::QueueRelease(_) => {
            if matches!(outcome, Outcome::Lease(l) if l.action == "noop") {
                None
            } else {
                lease_changed_event(outcome)
            }
        }
        Request::Orient(o) if o.claim_worker.is_some() => lease_changed_event(outcome),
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
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaList(_)
        | Request::Claims(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaInline(_)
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
        | Request::QueueUnpark(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Sync { .. }
        | Request::Health => None,
    }
}

#[cfg(test)]
mod tests {
    use super::event_for_request;
    use fes2_model::{EpistemicState, Outcome, QueueUnparkRequest, Request, WriteOutcome};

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
