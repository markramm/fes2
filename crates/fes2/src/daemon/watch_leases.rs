//! Announces leases claimed, renewed or released by another process, and lease changes a request
//! to this daemon makes that its own event does not report.
//!
//! The daemon keeps a view of the active leases and compares `leases.db` with it, always under
//! the session lock. Another FeS2 process that shares this cache logs its own `lease.changed`
//! row, so a difference takes that row's `seq`; a row is added only when nobody logged one (a
//! heartbeat, an expired lease, a process with another index).

use crate::daemon::events::DaemonEvent;
use crate::daemon::DaemonState;
use fes2_engine::EngineSession;
use fes2_model::{EntryKey, LeaseRecord};
use notify::Event;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

const LEASE_CHANGED: &str = "lease.changed";

/// The leases as last announced, and which log rows are already accounted for.
#[derive(Debug, Default)]
pub(crate) struct LeaseView {
    leases: BTreeMap<EntryKey, LeaseRecord>,
    /// The end of the log just before `leases` was last compared: older rows are accounted for.
    log_seq: u64,
    /// Later rows this daemon's own requests logged.
    own_rows: BTreeMap<EntryKey, u64>,
}

/// What to do with a lease change that has no log row yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unlogged {
    /// Log it now. For the watcher, which runs after a debounce.
    Append,
    /// Leave it: the process that made it may be about to log it.
    LeaveForWatcher,
}

struct LeaseChange {
    /// The lease as it is now, or as it was before it ended.
    record: LeaseRecord,
    action: &'static str,
}

impl LeaseChange {
    fn between(before: Option<&LeaseRecord>, now: Option<&LeaseRecord>) -> Option<Self> {
        let (record, action) = match (before, now) {
            (None, Some(now)) => (now, "claimed"),
            (Some(before), Some(now)) if before != now => (now, "renewed"),
            (Some(before), None) => (before, "released"),
            (Some(_), Some(_)) | (None, None) => return None,
        };
        Some(Self {
            record: record.clone(),
            action,
        })
    }

    fn lease(&self) -> Option<&LeaseRecord> {
        (self.action != "released").then_some(&self.record)
    }

    fn event(&self, library: &str, actor: &str, seq: Option<u64>) -> DaemonEvent {
        let rec = &self.record;
        let payload = json!({
            "library": library,
            "kb": rec.kb,
            "id": rec.id,
            "action": self.action,
            "lease": self.lease(),
            "worker_id": rec.worker_id,
        });
        let event = DaemonEvent::for_kb(LEASE_CHANGED, rec.kb.clone(), payload)
            .with_id(Some(rec.id.clone()))
            .with_actor(actor);
        match seq {
            Some(seq) => event.with_seq(seq),
            None => event,
        }
    }
}

impl LeaseView {
    pub(crate) fn read(session: &EngineSession) -> Self {
        // The log first: a row it misses belongs to a change the leases may not show yet. Unreadable,
        // it counts as empty, and later looks then find every row new.
        let log_seq = session.latest_change_seq().unwrap_or(0);
        Self {
            leases: active_leases(session).unwrap_or_default(),
            log_seq,
            own_rows: BTreeMap::new(),
        }
    }

    fn set(&mut self, key: EntryKey, lease: Option<&LeaseRecord>) {
        match lease {
            Some(rec) => self.leases.insert(key, rec.clone()),
            None => self.leases.remove(&key),
        };
    }

    fn changes(&self, current: &BTreeMap<EntryKey, LeaseRecord>) -> Vec<LeaseChange> {
        let ended = self.leases.keys().filter(|key| !current.contains_key(key));
        current
            .keys()
            .chain(ended)
            .filter_map(|key| LeaseChange::between(self.leases.get(key), current.get(key)))
            .collect()
    }

    /// The row another process logged for a change to `key`, if it has. `None` too when the log
    /// cannot be read: the event then goes out without that row, rather than not at all.
    fn logged_row(&self, session: &EngineSession, key: &EntryKey) -> Option<u64> {
        let own = self.own_rows.get(key).copied().unwrap_or(0);
        session
            .latest_entry_change(key, LEASE_CHANGED, self.log_seq.max(own))
            .ok()
            .flatten()
    }
}

pub(crate) fn is_leases_db_event(leases_dir: Option<&Path>, event: &Event) -> bool {
    let Some(dir) = leases_dir else {
        return false;
    };
    event.paths.iter().any(|p| {
        if !p.starts_with(dir) {
            return false;
        }
        p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
            name == "leases.db" || name == "leases.db-wal" || name == "leases.db-shm"
        })
    })
}

/// `None` when `leases.db` cannot be read just now, so that no lease is reported as ended.
fn active_leases(session: &EngineSession) -> Option<BTreeMap<EntryKey, LeaseRecord>> {
    let leases = session.active_leases().ok()?;
    Some(leases.into_iter().map(|rec| (rec.key(), rec)).collect())
}

fn append_row(session: &EngineSession, rec: &LeaseRecord, actor: &str) -> Option<u64> {
    session
        .record_change(&rec.kb, Some(&rec.id), None, LEASE_CHANGED, actor)
        .ok()
        .flatten()
}

pub(crate) fn diff_and_broadcast_leases(state: &DaemonState) {
    let Ok(session) = state.session.lock() else {
        return;
    };
    diff_and_broadcast_leases_locked(state, &session, Unlogged::Append);
}

/// Broadcasts one `lease.changed` event, with `source: "external_watch"`, for each lease that
/// changed since the last look. The caller holds `state.session`.
pub(crate) fn diff_and_broadcast_leases_locked(
    state: &DaemonState,
    session: &EngineSession,
    unlogged: Unlogged,
) {
    let Ok(log_seq) = session.latest_change_seq() else {
        return;
    };
    let Some(current) = active_leases(session) else {
        return;
    };
    let Ok(mut view) = state.lease_view.lock() else {
        return;
    };
    let mut found: Vec<(Option<u64>, LeaseChange)> = view
        .changes(&current)
        .into_iter()
        .map(|change| (view.logged_row(session, &change.record.key()), change))
        .collect();
    // In log order, then those with no row, which get the next ones.
    found.sort_by_key(|(seq, _)| seq.unwrap_or(u64::MAX));
    for (mut seq, change) in found {
        let key = change.record.key();
        let actor = change.record.worker_id.as_str();
        if seq.is_none() {
            if unlogged == Unlogged::LeaveForWatcher {
                continue;
            }
            seq = append_row(session, &change.record, actor);
        }
        let mut event = change.event(&state.library_name, actor, seq);
        event.payload["source"] = json!("external_watch");
        state.broadcast(event);
        view.set(key, change.lease());
    }
    view.log_seq = log_seq;
    view.own_rows.clear();
}

/// Accounts for the lease change made by the request that `own` reports, so the watcher does not
/// announce it as another process's. When `own` is not itself a `lease.changed` event (parking a
/// claimed item releases its lease), logs and broadcasts one. The caller holds `state.session`.
pub(crate) fn settle_request_lease_locked(
    state: &DaemonState,
    session: &EngineSession,
    own: &DaemonEvent,
) {
    let (Some(kb), Some(id)) = (&own.kb, &own.id) else {
        return;
    };
    let key = EntryKey::new(kb.as_str(), id.as_str());
    let Some(current) = active_leases(session) else {
        return;
    };
    let Ok(mut view) = state.lease_view.lock() else {
        return;
    };
    let mut row = own.seq;
    if own.name != LEASE_CHANGED {
        let Some(change) = LeaseChange::between(view.leases.get(&key), current.get(&key)) else {
            return;
        };
        let actor = own.actor.as_deref().unwrap_or("local");
        let seq = append_row(session, &change.record, actor);
        state.broadcast(change.event(&state.library_name, actor, seq));
        row = seq.unwrap_or(0);
    }
    view.set(key.clone(), current.get(&key));
    view.own_rows.insert(key, row);
}
