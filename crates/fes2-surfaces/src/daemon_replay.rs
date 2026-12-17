//! Bounded in-memory SSE replay ring buffer with monotonic sequence numbers and authz filtering.

use crate::daemon::SseEvent;
use crate::daemon_events::DaemonEvent;
use chrono::{SecondsFormat, Utc};
use fes2_engine::Authorizer;
use fes2_model::{Capability, Principal};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;

pub const DEFAULT_SSE_REPLAY_CAPACITY: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReplayPlan {
    UpToDate,
    Frames(Vec<SseEvent>),
    ResyncRequired {
        latest_seq: u64,
        oldest_available: u64,
    },
}

pub(crate) struct SseReplayBuffer {
    capacity: usize,
    next_seq: u64,
    events: VecDeque<SseEvent>,
}

impl SseReplayBuffer {
    pub(crate) fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            next_seq: 1,
            events: VecDeque::with_capacity(cap.min(DEFAULT_SSE_REPLAY_CAPACITY)),
        }
    }

    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        while self.events.len() > self.capacity {
            self.events.pop_front();
        }
    }

    pub(crate) fn latest_seq(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }

    pub(crate) fn oldest_available(&self) -> u64 {
        self.events.front().map_or(0, |e| e.seq)
    }

    pub(crate) fn record(&mut self, event: DaemonEvent) -> SseEvent {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let enriched = enrich_event_payload(seq, &event);
        let data_json = serde_json::to_string(&enriched).unwrap_or_else(|_| "{}".to_owned());
        let sse = SseEvent {
            seq,
            name: event.name,
            kb: event.kb,
            required_kbs: event.required_kbs,
            data_json,
        };
        if self.events.len() >= self.capacity {
            self.events.pop_front();
        }
        self.events.push_back(sse.clone());
        sse
    }

    pub(crate) fn plan_replay(
        &self,
        since_seq: u64,
        authorizer: &dyn Authorizer,
        principal: &Principal,
        kb_filter: Option<&str>,
    ) -> ReplayPlan {
        let latest = self.latest_seq();
        if latest == 0 {
            return if since_seq == 0 {
                ReplayPlan::UpToDate
            } else {
                ReplayPlan::ResyncRequired {
                    latest_seq: 0,
                    oldest_available: 0,
                }
            };
        }
        if since_seq == latest {
            return ReplayPlan::UpToDate;
        }
        let oldest = self.oldest_available();
        if since_seq > latest || since_seq.saturating_add(1) < oldest {
            return ReplayPlan::ResyncRequired {
                latest_seq: latest,
                oldest_available: oldest,
            };
        }

        let frames = self
            .events
            .iter()
            .filter(|evt| evt.seq > since_seq)
            .filter(|evt| {
                !evt.required_kbs.is_empty()
                    && evt
                        .required_kbs
                        .iter()
                        .all(|kb| authorizer.permits(principal, kb, Capability::Read))
            })
            .filter(|evt| kb_filter.is_none_or(|f| evt.matches_kb_filter(f)))
            .cloned()
            .collect();
        ReplayPlan::Frames(frames)
    }
}

pub(crate) fn enrich_event_payload(seq: u64, event: &DaemonEvent) -> Value {
    let mut obj = match &event.payload {
        Value::Object(map) => map.clone(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Map::new()
        }
    };
    obj.insert("seq".to_owned(), json!(seq));
    obj.insert(
        "ts".to_owned(),
        json!(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    obj.insert("op".to_owned(), json!(event.name));
    obj.insert("kb".to_owned(), json!(event.kb));
    obj.insert("id".to_owned(), json!(event.id));
    obj.insert("actor".to_owned(), json!(event.actor));
    obj.insert("changed_layers".to_owned(), json!(event.changed_layers));
    Value::Object(obj)
}

#[cfg(test)]
mod tests {
    use super::{ReplayPlan, SseReplayBuffer, DEFAULT_SSE_REPLAY_CAPACITY};
    use crate::daemon_events::DaemonEvent;
    use fes2_engine::{AllowAllAuthorizer, Authorizer};
    use fes2_model::{Capability, Principal};
    use serde_json::{json, Value};

    struct PublicOnlyAuth;

    impl Authorizer for PublicOnlyAuth {
        fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
            principal.actor == "admin" || (kb == "public" && matches!(cap, Capability::Read))
        }
    }

    #[test]
    fn replay_buffer_enforces_capacity_eviction_and_authz_filtering() {
        assert_eq!(DEFAULT_SSE_REPLAY_CAPACITY, 1024);
        let mut buf = SseReplayBuffer::new(3);
        let e1 = buf.record(
            DaemonEvent::for_kb("entry.created", "public".into(), json!({"extra": 1}))
                .with_id(Some("p-1".into()))
                .with_actor("admin")
                .with_changed_layers(vec!["body".into()]),
        );
        let e2 = buf.record(
            DaemonEvent::for_kb("entry.created", "secret".into(), json!({"extra": 2}))
                .with_id(Some("s-1".into()))
                .with_actor("admin"),
        );
        let e3 = buf.record(
            DaemonEvent::for_kb("entry.patched", "public".into(), json!({"extra": 3}))
                .with_id(Some("p-1".into()))
                .with_actor("admin"),
        );
        assert_eq!((e1.seq, e2.seq, e3.seq), (1, 2, 3));

        let parsed: Value = serde_json::from_str(&e1.data_json).unwrap();
        assert_eq!(parsed["seq"], 1);
        assert_eq!(parsed["op"], "entry.created");
        assert_eq!(parsed["kb"], "public");
        assert_eq!(parsed["id"], "p-1");
        assert_eq!(parsed["actor"], "admin");
        assert_eq!(parsed["changed_layers"], json!(["body"]));
        assert_eq!(parsed["extra"], 1);
        assert!(parsed["ts"].as_str().is_some());

        let reader = Principal::token("reader");
        let plan = buf.plan_replay(1, &PublicOnlyAuth, &reader, None);
        let ReplayPlan::Frames(frames) = plan else {
            panic!("expected frames");
        };
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].seq, 3);
        assert!(!frames[0].data_json.contains("secret"));

        // Push 2 more events -> ring retains [3, 4, 5], evicting 1 and 2.
        let _ = buf.record(DaemonEvent::for_kb(
            "entry.patched",
            "public".into(),
            json!({}),
        ));
        let _ = buf.record(DaemonEvent::for_kb(
            "entry.patched",
            "public".into(),
            json!({}),
        ));
        assert_eq!(
            buf.plan_replay(1, &AllowAllAuthorizer, &reader, None),
            ReplayPlan::ResyncRequired {
                latest_seq: 5,
                oldest_available: 3,
            }
        );
        let ReplayPlan::Frames(from_2) = buf.plan_replay(2, &AllowAllAuthorizer, &reader, None)
        else {
            panic!("since_seq=2 with oldest=3 must replay [3, 4, 5]");
        };
        assert_eq!(
            from_2.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4, 5]
        );
    }
}
