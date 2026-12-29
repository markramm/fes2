//! Notices leases claimed, renewed or released by another process. When `leases.db` changes on
//! disk, it compares the active leases with the previous snapshot, logs a `lease.changed` row in
//! the change log, and broadcasts each difference under the daemon session lock.
//!
//! Leases mutated by requests handled by this daemon refresh the shared snapshot before releasing
//! the session lock so the watcher does not announce the daemon's own lease changes a second time.

use crate::daemon::events::DaemonEvent;
use crate::daemon::DaemonState;
use fes2_engine::EngineSession;
use fes2_model::{EntryKey, LeaseRecord};
use notify::Event;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) type LeaseSnapshot = BTreeMap<EntryKey, LeaseRecord>;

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

pub(crate) fn snapshot_active_leases_from_session(
    session: &EngineSession,
) -> Option<LeaseSnapshot> {
    let leases = session.active_leases().ok()?;
    Some(leases.into_iter().map(|rec| (rec.key(), rec)).collect())
}

/// Replaces the daemon's lease snapshot without broadcasting; called under `state.session` lock
/// right after the daemon handles a lease-mutating request so `watch_leases` ignores it.
/// Skips the update on transient SQLite read error so active leases are never falsely cleared.
pub(crate) fn refresh_lease_snapshot_locked(state: &DaemonState, session: &EngineSession) {
    let Some(current) = snapshot_active_leases_from_session(session) else {
        return;
    };
    if let Ok(mut guard) = state.lease_snapshot.lock() {
        *guard = current;
    }
}

pub(crate) fn diff_and_broadcast_leases(state: &DaemonState) {
    let Ok(session) = state.session.lock() else {
        return;
    };
    diff_and_broadcast_leases_locked(state, &session);
}

/// Compares `leases.db` against `state.lease_snapshot` under the caller's held `state.session`
/// lock, recording a change-log row and broadcasting one `lease.changed` event per external diff.
/// Skips diffing on transient SQLite read error to avoid spurious mass release/claim churn.
pub(crate) fn diff_and_broadcast_leases_locked(state: &DaemonState, session: &EngineSession) {
    let Some(current) = snapshot_active_leases_from_session(session) else {
        return;
    };
    let Ok(mut prev) = state.lease_snapshot.lock() else {
        return;
    };
    for (key, rec) in &current {
        let changed = match prev.get(key) {
            None => Some("claimed"),
            Some(old) if old != rec => Some("renewed"),
            Some(_) => None,
        };
        if let Some(action) = changed {
            let seq = session
                .record_change(
                    &rec.kb,
                    Some(&rec.id),
                    None,
                    "lease.changed",
                    &rec.worker_id,
                )
                .ok()
                .flatten();
            let payload = json!({
                "library": state.library_name,
                "kb": rec.kb,
                "id": rec.id,
                "action": action,
                "lease": rec,
                "worker_id": rec.worker_id,
                "source": "external_watch",
            });
            let mut ev = DaemonEvent::for_kb("lease.changed", rec.kb.clone(), payload)
                .with_id(Some(rec.id.clone()))
                .with_actor(rec.worker_id.clone());
            if let Some(s) = seq {
                ev = ev.with_seq(s);
            }
            state.broadcast(ev);
        }
    }
    for (key, old) in prev.iter() {
        if !current.contains_key(key) {
            let seq = session
                .record_change(
                    &old.kb,
                    Some(&old.id),
                    None,
                    "lease.changed",
                    &old.worker_id,
                )
                .ok()
                .flatten();
            let payload = json!({
                "library": state.library_name,
                "kb": old.kb,
                "id": old.id,
                "action": "released",
                "lease": serde_json::Value::Null,
                "worker_id": old.worker_id,
                "source": "external_watch",
            });
            let mut ev = DaemonEvent::for_kb("lease.changed", old.kb.clone(), payload)
                .with_id(Some(old.id.clone()))
                .with_actor(old.worker_id.clone());
            if let Some(s) = seq {
                ev = ev.with_seq(s);
            }
            state.broadcast(ev);
        }
    }
    *prev = current;
}
