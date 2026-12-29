//! `changes`: what changed since a point the caller remembers, from the index's change log, or
//! between two commits, from git.

mod git;
pub(crate) mod record;

pub use record::{change_op, request_touches_leases};

use crate::library::KbHandle;
use crate::{EngineReadSession, ScopedLibrary};
use fes2_index::{ReplayLogPage, SqliteIndex};
use fes2_model::param_bounds::{parse_iso_date_or_rfc3339_utc, parse_relative_duration_secs};
use fes2_model::{
    Capability, ChangeRecord, ChangedEntry, ChangesOutcome, ChangesRequest, ErrorCode, FesError,
    Outcome, Principal,
};
use std::collections::BTreeMap;

impl EngineReadSession {
    /// Returns the change log's cache epoch identifier from a read-only pooled connection.
    pub fn change_log_epoch(&self) -> Result<String, FesError> {
        self.read_pool.with_reader(SqliteIndex::change_log_epoch)
    }

    /// Reads change-log rows after `after_seq` strictly scoped to KBs `principal` may read
    /// (and narrowed to `kb_filter` when given), for event-stream replay.
    pub fn replay_changes_after(
        &self,
        principal: &Principal,
        kb_filter: Option<&str>,
        after_seq: u64,
        limit: usize,
    ) -> Result<ReplayLogPage, FesError> {
        let ctx = std::sync::Arc::clone(
            &self
                .shared_ctx
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let scoped = ScopedLibrary::new(&ctx, principal, self.authorizer.as_ref());
        let kbs: Vec<String> = scoped
            .authorized_handles(Capability::Read)
            .into_iter()
            .map(|h| h.name().to_owned())
            .filter(|name| kb_filter.is_none_or(|f| name == f))
            .collect();
        self.read_pool
            .with_reader(|index| index.replay_changes_after(after_seq, &kbs, limit))
    }
}

pub(crate) fn exec_changes(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &ChangesRequest,
) -> Result<Outcome, FesError> {
    let handles = requested_handles(scoped, req.kb.as_deref())?;
    if let Some(range) = req.git.as_deref() {
        return git::exec_git_changes(scoped.library_name(), &handles, index, range)
            .map(Outcome::GitChanges);
    }
    let epoch = index.change_log_epoch()?;
    let start = parse_since(req.since.as_deref(), &epoch)?;
    let kbs: Vec<String> = handles.iter().map(|h| h.name().to_owned()).collect();
    let page = index.changes_after(start.after_seq, start.since_ms, &kbs, req.limit)?;
    let last = page.records.last().map_or(
        if page.more {
            start.after_seq
        } else {
            start.after_seq.max(page.latest_seq)
        },
        |r| r.seq,
    );
    Ok(Outcome::Changes(ChangesOutcome {
        library: scoped.library_name().to_owned(),
        next: format!("{epoch}:{last}"),
        resync_required: start.foreign_cursor || (start.from_cursor && page.gap),
        truncated: page.more,
        entries: fold_entries(&page.records),
        changes: page.records,
    }))
}

fn requested_handles<'a>(
    scoped: &ScopedLibrary<'a>,
    kb: Option<&str>,
) -> Result<Vec<&'a KbHandle>, FesError> {
    match kb.map(str::trim).filter(|k| !k.is_empty()) {
        Some(name) => Ok(vec![scoped.resolve_kb_for(Some(name), Capability::Read)?]),
        None => Ok(scoped.authorized_handles(Capability::Read)),
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Start {
    after_seq: u64,
    since_ms: Option<i64>,
    from_cursor: bool,
    /// The cursor names another cache's log: start over from what this one holds.
    foreign_cursor: bool,
}

/// Reads `since`: a cursor (`<epoch>:<seq>`), a duration (`2h`), or a date.
fn parse_since(since: Option<&str>, epoch: &str) -> Result<Start, FesError> {
    let Some(raw) = since.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Start::default());
    };
    if let Some((cursor_epoch, seq)) = raw.split_once(':').filter(|(e, s)| {
        !e.is_empty()
            && e.bytes().all(|b| b.is_ascii_hexdigit())
            && s.bytes().all(|b| b.is_ascii_digit())
            && !s.is_empty()
    }) {
        let seq: u64 = seq.parse().map_err(|_| bad_since(raw))?;
        return Ok(if cursor_epoch == epoch {
            Start {
                after_seq: seq,
                from_cursor: true,
                ..Start::default()
            }
        } else {
            Start {
                from_cursor: true,
                foreign_cursor: true,
                ..Start::default()
            }
        });
    }
    let since_ms = if let Some(secs) = parse_relative_duration_secs(raw) {
        chrono::Utc::now().timestamp_millis() - secs * 1000
    } else {
        parse_iso_date_or_rfc3339_utc(raw, "since")
            .map_err(|_| bad_since(raw))?
            .timestamp_millis()
    };
    Ok(Start {
        since_ms: Some(since_ms),
        ..Start::default()
    })
}

fn bad_since(raw: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("'since' must be a cursor from an earlier answer, a duration such as 2h, or a date; got '{raw}'"),
    )
}

/// Folds the records into one line per entry (or per file that is not an entry, or per KB for
/// a KB-wide record), newest first.
fn fold_entries(records: &[ChangeRecord]) -> Vec<ChangedEntry> {
    let mut by_key: BTreeMap<(String, Option<String>, Option<String>), ChangedEntry> =
        BTreeMap::new();
    for r in records {
        let key_path = if r.id.is_some() { None } else { r.path.clone() };
        let e = by_key
            .entry((r.kb.clone(), r.id.clone(), key_path))
            .or_insert_with(|| ChangedEntry {
                kb: r.kb.clone(),
                id: r.id.clone(),
                path: None,
                last_op: String::new(),
                last_ts: String::new(),
                last_seq: 0,
                changes: 0,
                actors: Vec::new(),
                changed_layers: Vec::new(),
            });
        e.changes += 1;
        e.last_op.clone_from(&r.op);
        e.last_ts.clone_from(&r.ts);
        e.last_seq = r.seq;
        if r.path.is_some() {
            e.path.clone_from(&r.path);
        }
        if !e.actors.contains(&r.actor) {
            e.actors.push(r.actor.clone());
        }
        for layer in &r.changed_layers {
            if !e.changed_layers.contains(layer) {
                e.changed_layers.push(layer.clone());
            }
        }
    }
    let mut entries: Vec<ChangedEntry> = by_key.into_values().collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.last_seq));
    entries
}

#[cfg(test)]
mod tests {
    use super::{parse_since, Start};

    #[test]
    fn since_reads_cursors_durations_and_dates() {
        let s = parse_since(Some("ab12cd34ef56:42"), "ab12cd34ef56").unwrap();
        assert_eq!(
            (s.after_seq, s.from_cursor, s.foreign_cursor),
            (42, true, false)
        );
        let other = parse_since(Some("000000000000:42"), "ab12cd34ef56").unwrap();
        assert!(other.foreign_cursor && other.after_seq == 0);
        assert!(parse_since(Some("2h"), "e").unwrap().since_ms.is_some());
        assert!(parse_since(Some("2026-12-28"), "e")
            .unwrap()
            .since_ms
            .is_some());
        assert!(parse_since(Some("2026-12-28T10:00:00Z"), "e")
            .unwrap()
            .since_ms
            .is_some());
        assert_eq!(parse_since(None, "e").unwrap(), Start::default());
        assert!(parse_since(Some("yesterday"), "e").is_err());
    }
}
