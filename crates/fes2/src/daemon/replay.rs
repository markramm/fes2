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
    pub(crate) visible_oldest_covered: u64,
    pub(crate) startup_seq: u64,
    pub(crate) global_latest: u64,
}

pub(crate) struct SseReplayBuffer {
    capacity: usize,
    startup_seq: u64,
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
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new(capacity: usize) -> Self {
        Self::new_with_startup_seq(capacity, 0)
    }

    pub(crate) fn new_with_startup_seq(capacity: usize, startup_seq: u64) -> Self {
        let cap = capacity.max(1);
        Self {
            capacity: cap,
            startup_seq,
            last_seq: startup_seq,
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
        let covers_from_seq = if event.covers_from_seq > 0 {
            event.covers_from_seq.min(seq)
        } else {
            seq
        };
        self.last_seq = self.last_seq.max(seq);
        let enriched = enrich_event_payload(seq, &event);
        let data_json = serde_json::to_string(&enriched).unwrap_or_else(|_| "{}".to_owned());
        let sse = SseEvent {
            seq,
            covers_from_seq,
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
        let visible_oldest_covered = visible_buffered.first().map_or(0, |e| e.covers_from_seq);
        let visible_after = visible_buffered
            .into_iter()
            .filter(|evt| evt.seq > since_seq)
            .cloned()
            .collect();
        let plan = self.plan_replay(since_seq, authorizer, principal, kb_filter);
        RingReplaySnapshot {
            plan,
            visible_after,
            visible_oldest_covered,
            startup_seq: self.startup_seq,
            global_latest: self.last_seq,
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
        covers_from_seq: rec.seq,
        name: rec.op,
        kb: Some(rec.kb.clone()),
        required_kbs: vec![rec.kb],
        data_json,
    }
}

/// Combines the in-memory ring snapshot with the SQLite change-log page.
///
/// When `since` is at or after the daemon's startup sequence and the ring has not evicted past
/// `since`, the ring is authoritative (preserving full payloads, multi-file `fs.synced`
/// coalescing, and multi-KB `commit.created` `ReadScope` rules, while concurrent writes after
/// registration arrive with full payloads through `rx`). Otherwise, the SQLite change log fills
/// only sequences strictly older than what the ring covers and at or below `ring.global_latest`.
/// `ResyncRequired` is returned only when the epoch mismatches or the log cannot reach `since`.
pub(crate) fn resolve_replay_with_log(
    ring: RingReplaySnapshot,
    log: ReplayLogPage,
    since: &ReplayCursor,
) -> ReplayPlan {
    if let Some(expected) = since.epoch() {
        if log.epoch.is_empty() || expected != log.epoch {
            return ReplayPlan::ResyncRequired {
                latest_seq: log.latest_seq,
                oldest_available: log.oldest_available,
            };
        }
    }
    if since.seq() >= ring.startup_seq && (ring.global_latest > 0 || log.latest_seq == 0) {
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
    let mut frames: Vec<SseEvent> = if ring.visible_oldest_covered > 0 {
        let mut combined: Vec<SseEvent> = log
            .records
            .into_iter()
            .filter(|r| r.seq < ring.visible_oldest_covered)
            .map(sse_event_from_change_record)
            .collect();
        combined.extend(ring.visible_after);
        combined.sort_by_key(|e| e.seq);
        combined
    } else {
        log.records
            .into_iter()
            .filter(|r| ring.global_latest == 0 || r.seq <= ring.global_latest)
            .map(sse_event_from_change_record)
            .collect()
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
#[path = "replay_tests.rs"]
mod tests;
