//! Keeps the most recent events in memory, numbered in order, so that a client that reconnects can
//! ask for what it missed.
//!
//! A client is sent only the events for KBs it may read. One that asks for events already dropped
//! from the buffer is told to resynchronize.

use crate::daemon::events::DaemonEvent;
use crate::daemon::SseEvent;
use chrono::{SecondsFormat, Utc};
use fes2_engine::Authorizer;
use fes2_model::{Capability, Principal};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};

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
    evicted_max_seq_by_kbs: BTreeMap<Vec<String>, u64>,
}

fn normalized_kb_key(required_kbs: &[String]) -> Vec<String> {
    let mut kbs = required_kbs.to_vec();
    kbs.sort();
    kbs.dedup();
    kbs
}

fn permits_kbs(
    required_kbs: &[String],
    authorizer: &dyn Authorizer,
    principal: &Principal,
) -> bool {
    !required_kbs.is_empty()
        && required_kbs
            .iter()
            .all(|kb| authorizer.permits(principal, kb, Capability::Read))
}

impl SseReplayBuffer {
    pub(crate) fn new(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            next_seq: 1,
            events: VecDeque::with_capacity(cap.min(DEFAULT_SSE_REPLAY_CAPACITY)),
            evicted_max_seq_by_kbs: BTreeMap::new(),
        }
    }

    fn evict_oldest(&mut self) {
        if let Some(evicted) = self.events.pop_front() {
            let key = normalized_kb_key(&evicted.required_kbs);
            if !key.is_empty() {
                self.evicted_max_seq_by_kbs
                    .entry(key)
                    .and_modify(|s| *s = (*s).max(evicted.seq))
                    .or_insert(evicted.seq);
            }
        }
    }

    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        while self.events.len() > self.capacity {
            self.evict_oldest();
        }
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
            self.evict_oldest();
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
        let visible_buffered: Vec<&SseEvent> = self
            .events
            .iter()
            .filter(|evt| permits_kbs(&evt.required_kbs, authorizer, principal))
            .filter(|evt| kb_filter.is_none_or(|f| evt.matches_kb_filter(f)))
            .collect();
        let visible_oldest = visible_buffered.first().map_or(0, |e| e.seq);
        let visible_latest_buffered = visible_buffered.last().map_or(0, |e| e.seq);
        let visible_evicted_max = self
            .evicted_max_seq_by_kbs
            .iter()
            .filter(|(kbs, _)| permits_kbs(kbs, authorizer, principal))
            .filter(|(kbs, _)| kb_filter.is_none_or(|f| kbs.iter().any(|kb| kb == f)))
            .map(|(_, &seq)| seq)
            .max()
            .unwrap_or(0);
        let visible_latest = visible_latest_buffered.max(visible_evicted_max);

        if visible_latest == 0 {
            return if since_seq == 0 {
                ReplayPlan::UpToDate
            } else {
                ReplayPlan::ResyncRequired {
                    latest_seq: 0,
                    oldest_available: 0,
                }
            };
        }
        if since_seq == visible_latest {
            return ReplayPlan::UpToDate;
        }
        if since_seq > visible_latest || visible_evicted_max > since_seq {
            return ReplayPlan::ResyncRequired {
                latest_seq: visible_latest,
                oldest_available: visible_oldest,
            };
        }

        let frames = visible_buffered
            .into_iter()
            .filter(|evt| evt.seq > since_seq)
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
    use crate::daemon::events::DaemonEvent;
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
        // For PublicOnlyAuth, evicted seq 2 belonged to `secret`, so since_seq=1 must NOT
        // trigger a spurious resync or leak secret seqs.
        let ReplayPlan::Frames(pub_from_1) = buf.plan_replay(1, &PublicOnlyAuth, &reader, None)
        else {
            panic!("reader since_seq=1 should replay [3, 4, 5] without spurious resync");
        };
        assert_eq!(
            pub_from_1.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4, 5]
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

    #[test]
    fn replay_resync_clamps_sequences_to_authorized_view() {
        let reader = Principal::token("reader");

        // Secret-only daemon must never leak global sequence numbers to an unauthorized reader.
        let mut secret_only = SseReplayBuffer::new(2);
        for i in 1..=4 {
            let _ = secret_only.record(DaemonEvent::for_kb(
                "entry.created",
                "secret".into(),
                json!({ "i": i }),
            ));
        }
        assert_eq!(
            secret_only.plan_replay(0, &PublicOnlyAuth, &reader, None),
            ReplayPlan::UpToDate
        );
        assert_eq!(
            secret_only.plan_replay(5, &PublicOnlyAuth, &reader, None),
            ReplayPlan::ResyncRequired {
                latest_seq: 0,
                oldest_available: 0,
            }
        );

        // Secret burst evicting a public event: reader caught up at seq 1 is UpToDate;
        // reader behind at seq 0 gets ResyncRequired clamped to latest_seq=1 (never seq 3).
        let mut mixed = SseReplayBuffer::new(2);
        let _ = mixed.record(DaemonEvent::for_kb(
            "entry.created",
            "public".into(),
            json!({}),
        ));
        let _ = mixed.record(DaemonEvent::for_kb(
            "entry.created",
            "secret".into(),
            json!({}),
        ));
        let _ = mixed.record(DaemonEvent::for_kb(
            "entry.created",
            "secret".into(),
            json!({}),
        ));
        assert_eq!(
            mixed.plan_replay(1, &PublicOnlyAuth, &reader, None),
            ReplayPlan::UpToDate
        );
        assert_eq!(
            mixed.plan_replay(0, &PublicOnlyAuth, &reader, None),
            ReplayPlan::ResyncRequired {
                latest_seq: 1,
                oldest_available: 0,
            }
        );
    }
}
