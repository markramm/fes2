//! Keeps the most recent events in memory, numbered in order, so that a client that reconnects can
//! ask for what it missed.
//!
//! A client is sent only the events for KBs it may read. One that asks for events already dropped
//! from the buffer is told to resynchronize.

use crate::daemon::events::DaemonEvent;
use crate::daemon::SseEvent;
use chrono::{SecondsFormat, Utc};
use fes2_engine::{Authorizer, ReplayLogPage};
use fes2_model::{Capability, ChangeRecord, Principal};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, VecDeque};

pub const DEFAULT_SSE_REPLAY_CAPACITY: usize = 1024;
/// Maximum number of change-log records replayed onto a resuming stream before asking the client
/// to resynchronize.
pub(crate) const MAX_LOG_REPLAY_FRAMES: usize = 4096;

/// Where a resuming subscriber starts: either a bare sequence number or a `<epoch>:<seq>` cursor
/// from `fes changes`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReplayCursor {
    Seq(u64),
    EpochSeq { epoch: String, seq: u64 },
}

impl ReplayCursor {
    pub(crate) fn seq(&self) -> u64 {
        match self {
            Self::Seq(s) | Self::EpochSeq { seq: s, .. } => *s,
        }
    }

    pub(crate) fn epoch(&self) -> Option<&str> {
        match self {
            Self::Seq(_) => None,
            Self::EpochSeq { epoch, .. } => Some(epoch.as_str()),
        }
    }

    /// Parses `<u64>` or `<hex-epoch>:<u64>` (matching `fes changes` `next`).
    pub(crate) fn parse_str(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if let Some((epoch, seq_str)) = trimmed.split_once(':') {
            if !epoch.is_empty()
                && epoch.bytes().all(|b| b.is_ascii_hexdigit())
                && !seq_str.is_empty()
                && seq_str.bytes().all(|b| b.is_ascii_digit())
            {
                let seq = seq_str.parse::<u64>().map_err(|_| {
                    format!("invalid cursor '{trimmed}'; expected <u64> or <epoch>:<u64>")
                })?;
                return Ok(Self::EpochSeq {
                    epoch: epoch.to_owned(),
                    seq,
                });
            }
            return Err(format!(
                "invalid cursor '{trimmed}'; expected <u64> or <epoch>:<u64>"
            ));
        }
        trimmed
            .parse::<u64>()
            .map(Self::Seq)
            .map_err(|_| format!("invalid cursor '{trimmed}'; expected <u64> or <epoch>:<u64>"))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReplayPlan {
    UpToDate,
    Frames(Vec<SseEvent>),
    ResyncRequired {
        latest_seq: u64,
        oldest_available: u64,
    },
}

pub(crate) struct RingReplaySnapshot {
    pub(crate) plan: ReplayPlan,
    pub(crate) visible_after: Vec<SseEvent>,
    pub(crate) visible_oldest: u64,
    pub(crate) visible_latest: u64,
}

pub(crate) struct SseReplayBuffer {
    capacity: usize,
    last_seq: u64,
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
            last_seq: 0,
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
        let seq = if event.seq > 0 {
            event.seq
        } else {
            self.last_seq.saturating_add(1)
        };
        self.last_seq = self.last_seq.max(seq);
        let enriched = enrich_event_payload(seq, &event);
        let data_json = serde_json::to_string(&enriched).unwrap_or_else(|_| "{}".to_owned());
        let sse = SseEvent {
            seq,
            name: event.name.to_owned(),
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

    pub(crate) fn snapshot_replay(
        &self,
        since_seq: u64,
        authorizer: &dyn Authorizer,
        principal: &Principal,
        kb_filter: Option<&str>,
    ) -> RingReplaySnapshot {
        let visible_buffered: Vec<&SseEvent> = self
            .events
            .iter()
            .filter(|evt| permits_kbs(&evt.required_kbs, authorizer, principal))
            .filter(|evt| kb_filter.is_none_or(|f| evt.matches_kb_filter(f)))
            .collect();
        let visible_oldest = visible_buffered.first().map_or(0, |e| e.seq);
        let visible_latest = visible_buffered.last().map_or(0, |e| e.seq);
        let visible_after = visible_buffered
            .into_iter()
            .filter(|evt| evt.seq > since_seq)
            .cloned()
            .collect();
        let plan = self.plan_replay(since_seq, authorizer, principal, kb_filter);
        RingReplaySnapshot {
            plan,
            visible_after,
            visible_oldest,
            visible_latest,
        }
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

pub(crate) fn sse_event_from_change_record(rec: ChangeRecord) -> SseEvent {
    let mut obj = Map::new();
    obj.insert("seq".to_owned(), json!(rec.seq));
    obj.insert("ts".to_owned(), json!(rec.ts));
    obj.insert("op".to_owned(), json!(rec.op));
    obj.insert("kb".to_owned(), json!(rec.kb));
    obj.insert("id".to_owned(), json!(rec.id));
    obj.insert("actor".to_owned(), json!(rec.actor));
    obj.insert("changed_layers".to_owned(), json!(rec.changed_layers));
    if let Some(path) = rec.path {
        obj.insert("path".to_owned(), json!(path));
    }
    let data_json = serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_owned());
    SseEvent {
        seq: rec.seq,
        name: rec.op,
        kb: Some(rec.kb.clone()),
        required_kbs: vec![rec.kb],
        data_json,
    }
}

/// Combines the in-memory ring snapshot with the SQLite change-log page. The ring serves frames
/// it still holds (with their full payloads); the log fills gaps evicted from the ring or
/// recorded before daemon startup. `ResyncRequired` is returned only when the epoch mismatches
/// or the log itself cannot reach `since`.
pub(crate) fn resolve_replay_with_log(
    ring: RingReplaySnapshot,
    log: ReplayLogPage,
    since: &ReplayCursor,
) -> ReplayPlan {
    if let Some(expected) = since.epoch() {
        if !log.epoch.is_empty() && expected != log.epoch {
            return ReplayPlan::ResyncRequired {
                latest_seq: log.latest_seq,
                oldest_available: log.oldest_available,
            };
        }
    }
    let log_has_before_ring = ring.visible_oldest > 0
        && log
            .records
            .first()
            .is_some_and(|r| r.seq < ring.visible_oldest);
    if !log_has_before_ring && log.latest_seq <= ring.visible_latest {
        match ring.plan {
            ReplayPlan::UpToDate => return ReplayPlan::UpToDate,
            ReplayPlan::Frames(frames) => return ReplayPlan::Frames(frames),
            ReplayPlan::ResyncRequired { .. } => {}
        }
    }
    if log.gap || log.more {
        return ReplayPlan::ResyncRequired {
            latest_seq: log.latest_seq,
            oldest_available: log.oldest_available,
        };
    }
    let mut frames: Vec<SseEvent> = if ring.visible_after.is_empty() {
        log.records
            .into_iter()
            .map(sse_event_from_change_record)
            .collect()
    } else {
        let mut combined: Vec<SseEvent> = log
            .records
            .into_iter()
            .filter(|r| r.seq < ring.visible_oldest || r.seq > ring.visible_latest)
            .map(sse_event_from_change_record)
            .collect();
        combined.extend(ring.visible_after);
        combined.sort_by_key(|e| e.seq);
        combined
    };
    frames.dedup_by_key(|e| e.seq);
    if frames.is_empty() {
        ReplayPlan::UpToDate
    } else {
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
    use super::{
        resolve_replay_with_log, ReplayCursor, ReplayPlan, SseReplayBuffer,
        DEFAULT_SSE_REPLAY_CAPACITY,
    };
    use crate::daemon::events::DaemonEvent;
    use fes2_engine::{AllowAllAuthorizer, Authorizer, ReplayLogPage};
    use fes2_model::{Capability, ChangeRecord, Principal};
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

    #[test]
    fn record_uses_event_seq_and_cursor_parser_accepts_epoch_and_bare_seq() {
        assert_eq!(
            ReplayCursor::parse_str("42").unwrap(),
            ReplayCursor::Seq(42)
        );
        assert_eq!(
            ReplayCursor::parse_str("ab12cd34ef56:7").unwrap(),
            ReplayCursor::EpochSeq {
                epoch: "ab12cd34ef56".into(),
                seq: 7,
            }
        );
        assert!(ReplayCursor::parse_str("soon").is_err());
        assert!(ReplayCursor::parse_str("zzzz:7").is_err());

        let mut buf = SseReplayBuffer::new(2);
        let e10 = buf
            .record(DaemonEvent::for_kb("entry.created", "public".into(), json!({})).with_seq(10));
        let e15 = buf
            .record(DaemonEvent::for_kb("entry.patched", "public".into(), json!({})).with_seq(15));
        assert_eq!((e10.seq, e15.seq), (10, 15));

        let reader = Principal::token("reader");
        let snap = buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None);
        let log = ReplayLogPage {
            epoch: "ab12cd34ef56".into(),
            records: vec![
                ChangeRecord {
                    seq: 6,
                    ts: "2026-12-29T00:00:00.000Z".into(),
                    kb: "public".into(),
                    id: Some("p-6".into()),
                    path: Some("p-6.md".into()),
                    op: "entry.created".into(),
                    actor: "a".into(),
                    changed_layers: Vec::new(),
                },
                ChangeRecord {
                    seq: 10,
                    ts: "2026-12-29T00:00:01.000Z".into(),
                    kb: "public".into(),
                    id: Some("p-10".into()),
                    path: None,
                    op: "entry.created".into(),
                    actor: "a".into(),
                    changed_layers: Vec::new(),
                },
                ChangeRecord {
                    seq: 15,
                    ts: "2026-12-29T00:00:02.000Z".into(),
                    kb: "public".into(),
                    id: Some("p-15".into()),
                    path: None,
                    op: "entry.patched".into(),
                    actor: "a".into(),
                    changed_layers: Vec::new(),
                },
            ],
            oldest_available: 6,
            latest_seq: 15,
            gap: false,
            more: false,
        };
        let merged = resolve_replay_with_log(
            snap,
            log.clone(),
            &ReplayCursor::EpochSeq {
                epoch: "ab12cd34ef56".into(),
                seq: 5,
            },
        );
        let ReplayPlan::Frames(frames) = merged else {
            panic!("expected frames");
        };
        assert_eq!(
            frames.iter().map(|f| f.seq).collect::<Vec<_>>(),
            vec![6, 10, 15]
        );

        let foreign = resolve_replay_with_log(
            buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
            log,
            &ReplayCursor::EpochSeq {
                epoch: "000000000000".into(),
                seq: 5,
            },
        );
        assert_eq!(
            foreign,
            ReplayPlan::ResyncRequired {
                latest_seq: 15,
                oldest_available: 6,
            }
        );
    }
}
