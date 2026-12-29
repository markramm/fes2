//! Keeps the most recent events in memory, numbered in order, so that a client that reconnects can
//! ask for what it missed.
//!
//! A client is sent only the events for KBs it may read. The change log supplies every row the
//! buffer does not hold: older ones, and those another process wrote. A client is told to
//! resynchronize only when the log no longer reaches its cursor.

use crate::daemon::events::DaemonEvent;
use crate::daemon::SseEvent;
use chrono::{SecondsFormat, Utc};
use fes2_engine::{Authorizer, ReplayLogPage};
use fes2_model::{Capability, ChangeRecord, FesError, Principal};
use serde_json::{json, Map, Value};
use std::collections::VecDeque;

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

/// What the buffer holds after a resuming subscriber's cursor.
pub(crate) struct RingReplaySnapshot {
    /// The events the subscriber may see, oldest first.
    pub(crate) visible: Vec<SseEvent>,
    /// The log rows every buffered event reports, including events withheld from the subscriber,
    /// as `(first, last)` spans in order.
    pub(crate) covered: Vec<(u64, u64)>,
}

impl RingReplaySnapshot {
    fn covering(&self, seq: u64) -> Option<(u64, u64)> {
        let i = self.covered.partition_point(|&(_, last)| last < seq);
        self.covered
            .get(i)
            .copied()
            .filter(|&(first, _)| first <= seq)
    }

    /// The last row in the unbroken run of covered rows that follows `after`.
    fn skip_covered(&self, mut after: u64) -> u64 {
        while let Some((_, last)) = self.covering(after.saturating_add(1)) {
            after = last;
        }
        after
    }
}

pub(crate) struct SseReplayBuffer {
    capacity: usize,
    last_seq: u64,
    events: VecDeque<SseEvent>,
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
            last_seq: startup_seq,
            events: VecDeque::with_capacity(cap.min(DEFAULT_SSE_REPLAY_CAPACITY)),
        }
    }

    pub(crate) fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity.max(1);
        while self.events.len() > self.capacity {
            self.events.pop_front();
        }
    }

    /// Turns `event` into what subscribers are sent, and keeps it for replay.
    ///
    /// An event the log could not record, or whose row is older than one already sent, goes out
    /// with no `seq` and is not kept: a made-up or repeated number would hide a later event. When
    /// it has a row, replay reads that from the log.
    pub(crate) fn record(&mut self, event: DaemonEvent) -> SseEvent {
        let seq = if event.seq > self.last_seq {
            event.seq
        } else {
            0
        };
        let enriched = enrich_event_payload(seq, &event);
        let data_json = serde_json::to_string(&enriched).unwrap_or_else(|_| "{}".to_owned());
        let sse = SseEvent {
            seq,
            covers_from_seq: event.covers_from_seq.min(seq),
            name: event.name.to_owned(),
            kb: event.kb,
            required_kbs: event.required_kbs,
            data_json,
        };
        if seq > 0 {
            self.last_seq = seq;
            if self.events.len() >= self.capacity {
                self.events.pop_front();
            }
            self.events.push_back(sse.clone());
        }
        sse
    }

    pub(crate) fn snapshot_replay(
        &self,
        since_seq: u64,
        authorizer: &dyn Authorizer,
        principal: &Principal,
        kb_filter: Option<&str>,
    ) -> RingReplaySnapshot {
        let after = || self.events.iter().filter(|evt| evt.seq > since_seq);
        RingReplaySnapshot {
            visible: after()
                .filter(|evt| permits_kbs(&evt.required_kbs, authorizer, principal))
                .filter(|evt| kb_filter.is_none_or(|f| evt.matches_kb_filter(f)))
                .cloned()
                .collect(),
            covered: after().map(|evt| (evt.covers_from_seq, evt.seq)).collect(),
        }
    }
}

/// The payload of the `fs.synced` event for a change sync found on disk, which the log records
/// per entry under names the stream does not use.
fn fs_synced_fields(rec: &ChangeRecord) -> Map<String, Value> {
    let ids: Vec<&String> = rec.id.iter().collect();
    let none: Vec<&String> = Vec::new();
    let removed = rec.op == "fs.removed";
    let mut obj = Map::new();
    obj.insert("files_indexed".to_owned(), json!(usize::from(!removed)));
    obj.insert("files_removed".to_owned(), json!(usize::from(removed)));
    let (changed_ids, removed_ids) = if removed {
        (&none, &ids)
    } else {
        (&ids, &none)
    };
    obj.insert("changed_ids".to_owned(), json!(changed_ids));
    obj.insert("removed_ids".to_owned(), json!(removed_ids));
    let paths: Vec<&String> = rec.path.iter().collect();
    obj.insert("changed_paths".to_owned(), json!(paths));
    if rec.id.is_none() {
        // The whole KB was indexed again: the row does not say which entries changed.
        obj.insert("truncated".to_owned(), json!(true));
    }
    obj
}

pub(crate) fn sse_event_from_change_record(rec: ChangeRecord) -> SseEvent {
    let found_on_disk = rec.op.starts_with("fs.");
    let (name, id, mut obj) = if found_on_disk {
        ("fs.synced".to_owned(), None, fs_synced_fields(&rec))
    } else {
        let mut obj = Map::new();
        if let Some(path) = &rec.path {
            obj.insert("path".to_owned(), json!(path));
        }
        (rec.op, rec.id, obj)
    };
    obj.insert("seq".to_owned(), json!(rec.seq));
    obj.insert("ts".to_owned(), json!(rec.ts));
    obj.insert("op".to_owned(), json!(name));
    obj.insert("kb".to_owned(), json!(rec.kb));
    obj.insert("id".to_owned(), json!(id));
    obj.insert("actor".to_owned(), json!(rec.actor));
    obj.insert("changed_layers".to_owned(), json!(rec.changed_layers));
    let data_json = serde_json::to_string(&Value::Object(obj)).unwrap_or_else(|_| "{}".to_owned());
    SseEvent {
        seq: rec.seq,
        covers_from_seq: rec.seq,
        name,
        kb: Some(rec.kb.clone()),
        required_kbs: vec![rec.kb],
        data_json,
    }
}

/// Combines the buffered events with every readable log row after `since` that none of them
/// reports. `read_log` returns the rows after a sequence number, a page at a time.
///
/// The caller must keep the daemon from broadcasting between taking `ring` and returning, so that
/// a row with no buffered event is one the daemon will not broadcast. Rows a buffered event does
/// report are left out even when the subscriber may not see that event (a commit across KBs).
pub(crate) fn plan_replay(
    ring: RingReplaySnapshot,
    since: &ReplayCursor,
    read_log: impl Fn(u64) -> Result<ReplayLogPage, FesError>,
) -> ReplayPlan {
    let mut unbuffered: Vec<ChangeRecord> = Vec::new();
    let mut after = ring.skip_covered(since.seq());
    loop {
        let Ok(page) = read_log(after) else {
            // Without the log there is no telling what is missing.
            return ReplayPlan::ResyncRequired {
                latest_seq: ring.visible.last().map_or(0, |e| e.seq),
                oldest_available: 0,
            };
        };
        let last_read = page.records.last().map(|r| r.seq);
        let foreign = since
            .epoch()
            .is_some_and(|epoch| page.epoch.is_empty() || epoch != page.epoch);
        unbuffered.extend(
            page.records
                .into_iter()
                .filter(|r| ring.covering(r.seq).is_none()),
        );
        if foreign || page.gap || unbuffered.len() > MAX_LOG_REPLAY_FRAMES {
            return ReplayPlan::ResyncRequired {
                latest_seq: page.latest_seq,
                oldest_available: page.oldest_available,
            };
        }
        match last_read {
            Some(seq) if page.more => after = ring.skip_covered(seq),
            _ => break,
        }
    }
    let mut frames = ring.visible;
    frames.extend(unbuffered.into_iter().map(sse_event_from_change_record));
    frames.sort_by_key(|e| e.seq);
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
    obj.insert("seq".to_owned(), json!((seq > 0).then_some(seq)));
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
