//! What a request changed, for the change log and the daemon's events.
//!
//! [`change_op`] names the change a finished request made, with the same names the daemon's
//! events use; [`dispatch_recording_changes`] runs a request and logs that change under the
//! caller's name, after any change sync found on disk that the request did not make.

use crate::library::recover::{after_failed_write, repeatable, set_aside_or};
use crate::session::dispatch::{build_semantic_ctx, dispatch_with_index, is_read_only_request};
use crate::sync::SyncDispatchMeta;
use crate::{EngineSession, LibraryContext, ScopedLibrary};
use fes2_index::{NewChange, SqliteIndex};
use fes2_model::{EntryKey, FesError, LeaseRecord, Outcome, Principal, Request};

/// Returns `true` for requests that may mutate ephemeral lease state in `leases.db`.
pub fn request_touches_leases(request: &Request) -> bool {
    matches!(
        request,
        Request::QueuePullNext(_)
            | Request::QueueClaim(_)
            | Request::QueueHeartbeat(_)
            | Request::QueueRelease(_)
            | Request::QueueSubmit(_)
            | Request::QueueReview(_)
            | Request::QueuePark(_)
            | Request::QueueUnpark(_)
            | Request::QueueTransition(_)
    ) || matches!(request, Request::Orient(req) if req.claim_worker.is_some())
}

/// The name of the change `req` made, given its `outcome`, or `None` if it changed nothing.
pub fn change_op(req: &Request, outcome: &Outcome) -> Option<&'static str> {
    let lease_changed = || {
        matches!(outcome, Outcome::Lease(_) | Outcome::QueueReview(_))
            || matches!(outcome, Outcome::Orient(o) if o.lease.is_some())
            || matches!(outcome, Outcome::QueuePullNext(p) if p.claimed && p.lease.is_some())
    };
    match req {
        Request::Create(c) if !c.dry_run => Some("entry.created"),
        Request::Patch(p) if !p.dry_run => {
            matches!(outcome, Outcome::Write(w) if w.changed).then_some("entry.patched")
        }
        Request::Move(m) if !m.dry_run => Some("entry.moved"),
        Request::Delete(d) if !d.dry_run => Some("entry.deleted"),
        Request::MetaAppend(_) | Request::MetaIngestProviso(_) | Request::QueueAbsorb(_) => {
            Some("meta.appended")
        }
        Request::MetaResolve(_) => Some("meta.resolved"),
        Request::ArtifactAttach(_) => Some("artifact.attached"),
        Request::ArtifactAttachLayer(_) => Some("artifact.layer_attached"),
        Request::ArtifactIngestProviso(_) => Some("artifact.ingested"),
        Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueTransition(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePullNext(_) => lease_changed().then_some("lease.changed"),
        Request::QueueRelease(_) => {
            let noop = matches!(outcome, Outcome::Lease(l) if l.action == "noop");
            (!noop && lease_changed()).then_some("lease.changed")
        }
        Request::Orient(o) if o.claim_worker.is_some() => {
            matches!(outcome, Outcome::Orient(oo) if oo.lease.is_some()).then_some("lease.changed")
        }
        Request::QueuePark(_) => {
            matches!(outcome, Outcome::Write(w) if w.changed).then_some("entry.patched")
        }
        Request::QueueUnpark(u) if !u.dry_run => {
            matches!(outcome, Outcome::Write(w) if w.changed).then_some("entry.patched")
        }
        Request::Commit(c) if !c.dry_run => {
            matches!(outcome, Outcome::Commit(co) if co.commit_sha.is_some())
                .then_some("commit.created")
        }
        Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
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
        | Request::Changes(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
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
        | Request::Sync { .. }
        | Request::Health => None,
    }
}

/// One row the log gets for a request's change.
struct OwnChange {
    kb: String,
    id: Option<String>,
    path: Option<String>,
    layers: Vec<String>,
}

fn own_changes(outcome: &Outcome) -> Vec<OwnChange> {
    let entry = |kb: &str, id: &str| OwnChange {
        kb: kb.to_owned(),
        id: Some(id.to_owned()),
        path: None,
        layers: Vec::new(),
    };
    match outcome {
        Outcome::Write(w) if !w.changed => Vec::new(),
        Outcome::Write(w) => vec![OwnChange {
            kb: w.kb.clone(),
            id: Some(w.id.clone()),
            path: Some(w.path.clone()),
            layers: w.changed_layers.clone(),
        }],
        Outcome::Meta(m) => vec![entry(&m.kb, &m.id)],
        Outcome::Lease(l) => vec![entry(&l.kb, &l.id)],
        Outcome::QueueReview(r) => vec![entry(&r.kb, &r.id)],
        Outcome::QueuePullNext(p) => p.lease.iter().map(|l| entry(&l.kb, &l.id)).collect(),
        Outcome::Orient(o) => o.lease.iter().map(|l| entry(&l.kb, &l.id)).collect(),
        Outcome::ArtifactAttach(a) => vec![OwnChange {
            kb: a.kb.clone(),
            id: None,
            path: None,
            layers: Vec::new(),
        }],
        Outcome::Commit(c) => c
            .committed_kbs
            .iter()
            .map(|kb| OwnChange {
                kb: kb.clone(),
                id: None,
                path: None,
                layers: Vec::new(),
            })
            .collect(),
        Outcome::Init(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaStaleDiff(_)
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
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => Vec::new(),
    }
}

/// Runs `request` and logs the change it made. Changes sync finds on disk while it runs are
/// held, and logged as `external` unless the request's own change accounts for them. Returns the
/// outcome alongside the `(first, last)` change-log sequence numbers of the rows that record the
/// request itself, if any.
pub(crate) fn dispatch_recording_changes(
    ctx: &LibraryContext,
    scoped: &ScopedLibrary<'_>,
    index: &mut SqliteIndex,
    request: Request,
    meta: &SyncDispatchMeta<'_>,
) -> Result<(Outcome, Option<(u64, u64)>), FesError> {
    if is_read_only_request(&request) || matches!(request, Request::Sync { .. }) {
        return dispatch_with_index(ctx, scoped, index, request, meta).map(|o| (o, None));
    }
    let snapshot = request.clone();
    index.begin_request_changes();
    let result = dispatch_with_index(ctx, scoped, index, request, meta);
    let op = result.as_ref().ok().and_then(|o| change_op(&snapshot, o));
    let rows: Vec<(&'static str, OwnChange)> = match (&result, op) {
        // A heartbeat only renews a lease; logging each would crowd real changes out of the log.
        (Ok(_), Some(_)) if matches!(snapshot, Request::QueueHeartbeat(_)) => Vec::new(),
        (Ok(outcome), Some(op)) => {
            let mut list: Vec<(&'static str, OwnChange)> =
                own_changes(outcome).into_iter().map(|c| (op, c)).collect();
            if let Outcome::Write(w) = outcome {
                if !w.dry_run && !w.link_rewrites.is_empty() {
                    let mut seen = std::collections::BTreeSet::new();
                    seen.insert((w.kb.as_str(), w.path.as_str()));
                    for rw in &w.link_rewrites {
                        if seen.insert((rw.kb.as_str(), rw.path.as_str())) {
                            // The write is on disk: log it by path if its id cannot be read.
                            let id = index
                                .entry_id_by_rel_path(&rw.kb, &rw.path)
                                .unwrap_or_default();
                            list.push((
                                "entry.patched",
                                OwnChange {
                                    kb: rw.kb.clone(),
                                    id,
                                    path: Some(rw.path.clone()),
                                    layers: vec!["body".to_owned()],
                                },
                            ));
                        }
                    }
                }
            }
            list
        }
        _ => Vec::new(),
    };
    let actor = scoped.principal().actor.as_str();
    let absorb = result
        .is_ok()
        .then(|| absorbed_op(&snapshot, op))
        .flatten()
        .map(|op| (op, actor));
    let own: Vec<NewChange<'_>> = rows
        .iter()
        .map(|(op, c)| NewChange {
            kb: &c.kb,
            id: c.id.as_deref(),
            path: c.path.as_deref(),
            op,
            actor,
            changed_layers: &c.layers,
        })
        .collect();
    // The write is already on disk: a change log that cannot be written must not turn its
    // success into an error a caller might retry.
    let logged = index.finish_request_changes(&own, absorb).ok().flatten();
    // The rows named for the request come first; those for links a move rewrote follow.
    let named = rows
        .iter()
        .filter(|(row_op, _)| Some(*row_op) == op)
        .count() as u64;
    let seq_span = logged.map(|(first, last)| match named {
        0 => (first, last),
        n => (first, last.min(first + n - 1)),
    });
    result.map(|o| (o, seq_span))
}

impl EngineSession {
    /// Executes `request` and returns both its [`Outcome`] and the `(first, last)` change-log
    /// sequence numbers of the rows that record it under [`change_op`]'s name, if any. The rows
    /// for links a move rewrote in other files are not among them.
    pub fn execute_as_with_seq(
        &mut self,
        principal: &Principal,
        request: Request,
    ) -> Result<(Outcome, Option<(u64, u64)>), FesError> {
        fes2_model::param_bounds::validate_request_params(&request)?;
        if self.index.is_replaced(&self.ctx.cache_db_path) {
            self.reopen_index()?;
        }
        let again = repeatable(&request);
        match (self.dispatch_once(principal, request), again) {
            (Err(err), Some(request)) => {
                set_aside_or(&self.ctx, self.index.file_id(), err)?;
                self.reopen_index()?;
                self.dispatch_once(principal, request)
            }
            (Err(err), None) => Err(after_failed_write(&self.ctx, self.index.file_id(), err)),
            (ok, _) => ok,
        }
    }

    fn dispatch_once(
        &mut self,
        principal: &Principal,
        request: Request,
    ) -> Result<(Outcome, Option<(u64, u64)>), FesError> {
        let scoped = ScopedLibrary::new(&self.ctx, principal, self.authorizer.as_ref());
        let sem = build_semantic_ctx(
            #[cfg(feature = "semantic")]
            self.embedder.as_deref(),
            #[cfg(feature = "semantic")]
            self.reranker.as_deref(),
        );
        dispatch_recording_changes(
            &self.ctx,
            &scoped,
            &mut self.index,
            request,
            &SyncDispatchMeta {
                files_indexed: 0,
                files_removed: 0,
                warnings: Vec::new(),
                already_synced: false,
                semantic: &sem,
            },
        )
    }

    /// Appends one change-log row and returns its assigned sequence number.
    pub fn record_change(
        &self,
        kb: &str,
        id: Option<&str>,
        path: Option<&str>,
        op: &str,
        actor: &str,
    ) -> Result<Option<u64>, FesError> {
        let kbs = [kb.to_owned()];
        let span = self.record_change_in_kbs(&kbs, id, path, op, actor)?;
        Ok(span.map(|(_, last)| last))
    }

    /// Appends one change-log row per KB, all together so that no other process's row falls
    /// between them, and returns the `(first, last)` sequence numbers assigned.
    pub fn record_change_in_kbs(
        &self,
        kbs: &[String],
        id: Option<&str>,
        path: Option<&str>,
        op: &str,
        actor: &str,
    ) -> Result<Option<(u64, u64)>, FesError> {
        let rows: Vec<NewChange<'_>> = kbs
            .iter()
            .map(|kb| NewChange {
                kb,
                id,
                path,
                op,
                actor,
                changed_layers: &[],
            })
            .collect();
        self.index.record_changes_span(&rows)
    }

    /// The newest change-log row after `after_seq` that records `op` on the entry `key`.
    pub fn latest_entry_change(
        &self,
        key: &EntryKey,
        op: &str,
        after_seq: u64,
    ) -> Result<Option<u64>, FesError> {
        self.index.latest_entry_change(key, op, after_seq)
    }

    /// Returns the change log's cache epoch identifier.
    pub fn change_log_epoch(&self) -> Result<String, FesError> {
        self.index.change_log_epoch()
    }

    /// Returns the newest sequence number currently in the change log (`0` when empty).
    pub fn latest_change_seq(&self) -> Result<u64, FesError> {
        self.index.latest_change_seq()
    }

    /// Lists all active ephemeral leases across the session's mounted KBs.
    pub fn active_leases(&self) -> Result<Vec<LeaseRecord>, FesError> {
        let kb_roots: Vec<(&str, &str)> = self
            .ctx
            .handles()
            .map(|h| (h.root_key(), h.name()))
            .collect();
        self.index.list_active_leases_for_roots(&kb_roots)
    }
}

/// The op under which to log what sync finds during `req`, for requests whose effects sync
/// discovers rather than the outcome listing them.
fn absorbed_op(req: &Request, op: Option<&'static str>) -> Option<&'static str> {
    if let Request::MetaInline(m) = req {
        return (!m.dry_run).then_some("entry.patched");
    }
    let artifact = matches!(
        req,
        Request::ArtifactAttach(_)
            | Request::ArtifactAttachLayer(_)
            | Request::ArtifactIngestProviso(_)
    );
    op.filter(|_| artifact)
}
