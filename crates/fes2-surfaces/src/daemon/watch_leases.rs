//! Notices leases claimed, renewed or released by another process. When `leases.db` changes on
//! disk, it compares the active leases with the previous snapshot and broadcasts a `lease.changed`
//! event for each difference.

use crate::daemon::events::DaemonEvent;
use crate::daemon::DaemonState;
use fes2_model::{EntryKey, LeaseRecord, Outcome, Principal, QueueBoardRequest, Request};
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

pub(crate) fn snapshot_active_leases(state: &DaemonState) -> LeaseSnapshot {
    let principal = Principal::local("daemon-watch");
    let req = Request::QueueBoard(QueueBoardRequest {
        summary: true,
        ..QueueBoardRequest::default()
    });
    let Ok(Outcome::QueueBoard(board)) = state.read_session.execute_as(&principal, req) else {
        return LeaseSnapshot::new();
    };
    board
        .active_leases
        .into_iter()
        .map(|rec| (rec.key(), rec))
        .collect()
}

pub(crate) fn diff_and_broadcast_leases(state: &DaemonState, prev: &mut LeaseSnapshot) {
    let current = snapshot_active_leases(state);
    for (key, rec) in &current {
        let changed = match prev.get(key) {
            None => Some("claimed"),
            Some(old) if old != rec => Some("renewed"),
            Some(_) => None,
        };
        if let Some(action) = changed {
            let payload = json!({
                "library": state.library_name,
                "kb": rec.kb,
                "id": rec.id,
                "action": action,
                "lease": rec,
                "worker_id": rec.worker_id,
                "source": "external_watch",
            });
            state.broadcast(
                DaemonEvent::for_kb("lease.changed", rec.kb.clone(), payload)
                    .with_id(Some(rec.id.clone()))
                    .with_actor(rec.worker_id.clone()),
            );
        }
    }
    for (key, old) in prev.iter() {
        if !current.contains_key(key) {
            let payload = json!({
                "library": state.library_name,
                "kb": old.kb,
                "id": old.id,
                "action": "released",
                "lease": serde_json::Value::Null,
                "worker_id": old.worker_id,
                "source": "external_watch",
            });
            state.broadcast(
                DaemonEvent::for_kb("lease.changed", old.kb.clone(), payload)
                    .with_id(Some(old.id.clone()))
                    .with_actor(old.worker_id.clone()),
            );
        }
    }
    *prev = current;
}
