//! The change log: one row per change FeS2 makes or finds on disk, in one sequence.
//!
//! Writes append the change they made; sync appends what it found changed on disk. The sequence
//! is SQLite's `AUTOINCREMENT`, so numbers never repeat within one cache. The cache's `epoch`, a
//! random name chosen when the log is created, tells a cursor from an older cache apart.
//! The log keeps [`KEEP_DAYS`] days and at most [`KEEP_ROWS`] rows.

use crate::sync::entry::sql_err;
use crate::SqliteIndex;
use chrono::{DateTime, SecondsFormat, Utc};
use fes2_model::{ChangeRecord, FesError};
use rusqlite::{params, params_from_iter, OptionalExtension};

/// How long the log keeps a record.
pub const KEEP_DAYS: i64 = 30;
/// The most records the log keeps.
pub const KEEP_ROWS: i64 = 100_000;
/// Pruning runs once in this many appends.
const PRUNE_EVERY: i64 = 256;

/// A change to append to the log.
#[derive(Debug, Clone, Copy)]
pub struct NewChange<'a> {
    pub kb: &'a str,
    pub id: Option<&'a str>,
    pub path: Option<&'a str>,
    pub op: &'a str,
    pub actor: &'a str,
    pub changed_layers: &'a [String],
}

/// The records after a sequence number, and whether the log still holds everything after it.
#[derive(Debug, Clone, Default)]
pub struct ChangePage {
    pub records: Vec<ChangeRecord>,
    /// More records follow the last one returned.
    pub more: bool,
    /// The log no longer holds every record after the requested number.
    pub gap: bool,
    /// The newest sequence number in the log (0 when it is empty).
    pub latest_seq: u64,
}

/// Change-log rows after a sequence number, scoped to authorized KBs for event-stream replay.
#[derive(Debug, Clone, Default)]
pub struct ReplayLogPage {
    pub epoch: String,
    pub records: Vec<ChangeRecord>,
    /// Oldest sequence number currently in the log for the authorized KBs (`0` if none).
    pub oldest_available: u64,
    /// Newest sequence number currently in the log for the authorized KBs (`0` if none).
    pub latest_seq: u64,
    /// True when the log cannot guarantee every change after `after_seq` is still present.
    pub gap: bool,
    /// True when more than `limit` records matched after `after_seq`.
    pub more: bool,
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn ms_to_rfc3339(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl SqliteIndex {
    /// The name of this cache's log, which a cursor carries so it is not used against another.
    pub fn change_log_epoch(&self) -> Result<String, FesError> {
        if let Some(epoch) = self
            .conn
            .query_row(
                "SELECT value FROM idx_change_meta WHERE key = 'epoch'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(sql_err)?
        {
            return Ok(epoch);
        }
        if self.read_only {
            return Ok(String::new());
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO idx_change_meta (key, value)
                 VALUES ('epoch', lower(hex(randomblob(6))))",
                [],
            )
            .map_err(sql_err)?;
        self.conn
            .query_row(
                "SELECT value FROM idx_change_meta WHERE key = 'epoch'",
                [],
                |r| r.get(0),
            )
            .map_err(sql_err)
    }

    /// Appends `changes` and returns the `(first, last)` sequence numbers assigned, or `None` if
    /// nothing was appended (no changes, or a read-only cache).
    pub fn record_changes_span(
        &self,
        changes: &[NewChange<'_>],
    ) -> Result<Option<(u64, u64)>, FesError> {
        if changes.is_empty() || self.read_only {
            return Ok(None);
        }
        self.change_log_epoch()?;
        let ts = now_ms();
        let tx = self.conn.unchecked_transaction().map_err(sql_err)?;
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO idx_change (ts_ms, kb, id, path, op, actor, layers)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .map_err(sql_err)?;
        let mut first = 0i64;
        let mut last = 0i64;
        for c in changes {
            stmt.execute(params![
                ts,
                c.kb,
                c.id,
                c.path,
                c.op,
                c.actor,
                c.changed_layers.join(",")
            ])
            .map_err(sql_err)?;
            last = tx.last_insert_rowid();
            if first == 0 {
                first = last;
            }
        }
        drop(stmt);
        tx.commit().map_err(sql_err)?;
        if last % PRUNE_EVERY < changes.len() as i64 {
            self.prune_change_log(ts)?;
        }
        match (u64::try_from(first).ok(), u64::try_from(last).ok()) {
            (Some(f), Some(l)) => Ok(Some((f, l))),
            _ => Ok(None),
        }
    }

    /// Appends `changes` and returns the last sequence number given, or `None` if nothing was
    /// appended (no changes, or a read-only cache).
    pub fn record_changes(&self, changes: &[NewChange<'_>]) -> Result<Option<u64>, FesError> {
        Ok(self.record_changes_span(changes)?.map(|(_, last)| last))
    }

    /// The newest sequence number currently in the change log (`0` when empty).
    pub fn latest_change_seq(&self) -> Result<u64, FesError> {
        let latest: i64 = self
            .conn
            .query_row("SELECT COALESCE(MAX(seq), 0) FROM idx_change", [], |r| {
                r.get(0)
            })
            .map_err(sql_err)?;
        Ok(u64::try_from(latest).unwrap_or(0))
    }

    fn prune_change_log(&self, now: i64) -> Result<(), FesError> {
        let cutoff = now - KEEP_DAYS * 86_400_000;
        self.conn
            .execute(
                "DELETE FROM idx_change WHERE ts_ms < ?1
                    OR seq <= (SELECT MAX(seq) FROM idx_change) - ?2",
                params![cutoff, KEEP_ROWS],
            )
            .map_err(sql_err)?;
        Ok(())
    }

    /// The records after `after_seq` in `kbs`, at or after `since_ms` if given, oldest first,
    /// at most `limit`. `kbs` is always a filter: an empty list matches nothing, so a caller
    /// who may read no KB is never shown every KB.
    pub fn changes_after(
        &self,
        after_seq: u64,
        since_ms: Option<i64>,
        kbs: &[String],
        limit: usize,
    ) -> Result<ChangePage, FesError> {
        let (oldest, latest): (i64, i64) = self
            .conn
            .query_row(
                "SELECT COALESCE(MIN(seq), 0), COALESCE(MAX(seq), 0) FROM idx_change",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(sql_err)?;
        let latest_seq = u64::try_from(latest).unwrap_or(0);
        // Sequence numbers are never reused, so `seq` itself tells whether rows were dropped:
        // the log is complete after `after_seq` only if its oldest row is the next one, or if
        // nothing at all came after.
        let gap =
            after_seq < latest_seq && i64::try_from(after_seq).unwrap_or(i64::MAX) + 1 < oldest;
        let mut sql = String::from(
            "SELECT seq, ts_ms, kb, id, path, op, actor, layers FROM idx_change WHERE seq > ?",
        );
        let mut args: Vec<rusqlite::types::Value> =
            vec![i64::try_from(after_seq).unwrap_or(i64::MAX).into()];
        if let Some(ms) = since_ms {
            sql.push_str(" AND ts_ms >= ?");
            args.push(ms.into());
        }
        sql.push_str(" AND kb IN (");
        sql.push_str(&vec!["?"; kbs.len()].join(", "));
        sql.push(')');
        args.extend(kbs.iter().map(|kb| kb.clone().into()));
        sql.push_str(" ORDER BY seq LIMIT ?");
        args.push(
            i64::try_from(limit.saturating_add(1))
                .unwrap_or(i64::MAX)
                .into(),
        );
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let mut records = stmt
            .query_map(params_from_iter(args), |r| {
                let layers: String = r.get(7)?;
                Ok(ChangeRecord {
                    seq: u64::try_from(r.get::<_, i64>(0)?).unwrap_or(0),
                    ts: ms_to_rfc3339(r.get(1)?),
                    kb: r.get(2)?,
                    id: r.get(3)?,
                    path: r.get(4)?,
                    op: r.get(5)?,
                    actor: r.get(6)?,
                    changed_layers: layers
                        .split(',')
                        .filter(|l| !l.is_empty())
                        .map(str::to_owned)
                        .collect(),
                })
            })
            .map_err(sql_err)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql_err)?;
        let more = records.len() > limit;
        records.truncate(limit);
        Ok(ChangePage {
            records,
            more,
            gap,
            latest_seq,
        })
    }

    /// Reads change-log rows after `after_seq` strictly scoped to `kbs`, returning bounds clamped
    /// to those KBs so replay and `stream.resync_required` never leak unauthorized KB sequences.
    pub fn replay_changes_after(
        &self,
        after_seq: u64,
        kbs: &[String],
        limit: usize,
    ) -> Result<ReplayLogPage, FesError> {
        let epoch = self.change_log_epoch()?;
        if kbs.is_empty() {
            return Ok(ReplayLogPage {
                epoch,
                gap: after_seq > 0,
                ..ReplayLogPage::default()
            });
        }
        let global_oldest: i64 = self
            .conn
            .query_row("SELECT COALESCE(MIN(seq), 0) FROM idx_change", [], |r| {
                r.get(0)
            })
            .map_err(sql_err)?;
        let placeholders = vec!["?"; kbs.len()].join(", ");
        let bounds_sql = format!(
            "SELECT COALESCE(MIN(seq), 0), COALESCE(MAX(seq), 0) FROM idx_change WHERE kb IN ({placeholders})"
        );
        let kb_args: Vec<rusqlite::types::Value> = kbs.iter().cloned().map(Into::into).collect();
        let (vis_oldest, vis_latest): (i64, i64) = self
            .conn
            .query_row(
                &bounds_sql,
                params_from_iter(kb_args.iter().cloned()),
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(sql_err)?;
        let oldest_available = u64::try_from(vis_oldest).unwrap_or(0);
        let latest_seq = u64::try_from(vis_latest).unwrap_or(0);
        if latest_seq == 0 {
            return Ok(ReplayLogPage {
                epoch,
                gap: after_seq > 0,
                ..ReplayLogPage::default()
            });
        }
        if after_seq > latest_seq {
            return Ok(ReplayLogPage {
                epoch,
                oldest_available,
                latest_seq,
                gap: true,
                ..ReplayLogPage::default()
            });
        }
        if after_seq == latest_seq {
            return Ok(ReplayLogPage {
                epoch,
                oldest_available,
                latest_seq,
                ..ReplayLogPage::default()
            });
        }
        let pruned_gap = global_oldest > 0
            && i64::try_from(after_seq)
                .unwrap_or(i64::MAX)
                .saturating_add(1)
                < global_oldest;
        if pruned_gap {
            return Ok(ReplayLogPage {
                epoch,
                oldest_available,
                latest_seq,
                gap: true,
                ..ReplayLogPage::default()
            });
        }
        let page = self.changes_after(after_seq, None, kbs, limit)?;
        Ok(ReplayLogPage {
            epoch,
            records: page.records,
            oldest_available,
            latest_seq,
            gap: false,
            more: page.more,
        })
    }
}

/// A change sync found on disk, waiting to be logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundChange {
    pub kb: String,
    pub id: Option<String>,
    pub path: Option<String>,
    pub op: &'static str,
}

/// The `op` of a file sync found changed on disk.
pub const FS_CHANGED: &str = "fs.changed";
/// The `op` of an entry whose file sync found gone.
pub const FS_REMOVED: &str = "fs.removed";
/// The `op` of a KB sync had to index again from scratch (its `kb.yaml` changed, or the cache
/// format did): every entry may have changed, so a reader should reload the KB.
pub const FS_REINDEXED: &str = "fs.reindexed";
/// The actor of a change FeS2 found on disk rather than made.
pub const EXTERNAL_ACTOR: &str = "external";

impl SqliteIndex {
    pub(crate) fn found_changes(
        &self,
        kb: &str,
        force_full: bool,
        stats: &crate::KbSyncStats,
    ) -> Vec<FoundChange> {
        if force_full {
            return vec![FoundChange {
                kb: kb.to_owned(),
                id: None,
                path: None,
                op: FS_REINDEXED,
            }];
        }
        let changed = stats.changed_ids.iter().map(|id| FoundChange {
            kb: kb.to_owned(),
            id: Some(id.clone()),
            path: self.entry_rel_path(kb, id),
            op: FS_CHANGED,
        });
        let removed = stats.removed_ids.iter().map(|id| FoundChange {
            kb: kb.to_owned(),
            id: Some(id.clone()),
            path: None,
            op: FS_REMOVED,
        });
        changed.chain(removed).collect()
    }

    /// Logs `found` as changes made outside FeS2, or holds them while a request runs. Returns the
    /// `(first, last)` sequence numbers appended, if rows were written immediately.
    pub(crate) fn note_found_changes(
        &mut self,
        found: Vec<FoundChange>,
    ) -> Result<Option<(u64, u64)>, FesError> {
        if found.is_empty() {
            return Ok(None);
        }
        if let Some(held) = self.request_changes.as_mut() {
            held.extend(found);
            return Ok(None);
        }
        self.record_found(&found)
    }

    fn record_found(&self, found: &[FoundChange]) -> Result<Option<(u64, u64)>, FesError> {
        let rows: Vec<NewChange<'_>> = found
            .iter()
            .map(|f| NewChange {
                kb: &f.kb,
                id: f.id.as_deref(),
                path: f.path.as_deref(),
                op: f.op,
                actor: EXTERNAL_ACTOR,
                changed_layers: &[],
            })
            .collect();
        self.record_changes_span(&rows)
    }

    /// Starts holding the changes sync finds, because a request is about to write: the writes
    /// re-sync the KB, and those syncs find the request's own files changed.
    pub fn begin_request_changes(&mut self) {
        self.request_changes = Some(Vec::new());
    }

    /// Drops a held `FoundChange` for `(kb, id)` (for example, the `fs.removed` row emitted when a
    /// path-derived entry is renamed by `fes move`, which is already represented by `entry.moved`).
    pub fn discard_held_found_change(&mut self, kb: &str, id: &str) {
        if let Some(held) = self.request_changes.as_mut() {
            held.retain(|f| !(f.kb == kb && f.id.as_deref() == Some(id) && f.op == FS_REMOVED));
        }
    }

    /// Ends a request: logs what sync found that `own` does not account for, then `own`.
    /// Found changes go in as `external`, unless `absorb` names the `(op, actor)` of a request
    /// whose effects sync discovers rather than the request reporting them (`meta_inline`
    /// rewrites many entries; an artifact attach re-checks the entries citing it): then they are
    /// that request's. Returns the `(first, last)` sequence numbers given to `own` (or absorbed
    /// rows if `own` is empty), if any.
    pub fn finish_request_changes(
        &mut self,
        own: &[NewChange<'_>],
        absorb: Option<(&str, &str)>,
    ) -> Result<Option<(u64, u64)>, FesError> {
        let held = self.request_changes.take().unwrap_or_default();
        let covered = |f: &FoundChange| {
            own.iter().any(|o| {
                o.kb == f.kb
                    && ((f.id.is_some() && o.id == f.id.as_deref())
                        || (f.path.is_some() && o.path == f.path.as_deref()))
            })
        };
        let outside: Vec<FoundChange> = held.into_iter().filter(|f| !covered(f)).collect();
        let absorbed_span = match absorb {
            Some((op, actor)) => {
                let rows: Vec<NewChange<'_>> = outside
                    .iter()
                    .map(|f| NewChange {
                        kb: &f.kb,
                        id: f.id.as_deref(),
                        path: f.path.as_deref(),
                        op,
                        actor,
                        changed_layers: &[],
                    })
                    .collect();
                self.record_changes_span(&rows)?
            }
            None => {
                self.record_found(&outside)?;
                None
            }
        };
        let own_span = self.record_changes_span(own)?;
        Ok(own_span.or(absorbed_span))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::NewChange;
    use crate::SqliteIndex;

    #[test]
    fn a_cursor_the_log_no_longer_reaches_reports_a_gap() {
        let dir = tempfile::TempDir::new().unwrap();
        let idx = SqliteIndex::open(&dir.path().join("index.db")).unwrap();
        let c = NewChange {
            kb: "k",
            id: Some("a"),
            path: None,
            op: "entry.patched",
            actor: "x",
            changed_layers: &[],
        };
        assert_eq!(idx.record_changes(&[c, c, c]).unwrap(), Some(3));
        idx.conn
            .execute("DELETE FROM idx_change WHERE seq <= 2", [])
            .unwrap();
        let k = ["k".to_owned()];
        assert!(idx.changes_after(1, None, &k, 10).unwrap().gap);
        assert!(idx
            .changes_after(0, None, &[], 10)
            .unwrap()
            .records
            .is_empty());
        let from_two = idx.changes_after(2, None, &k, 10).unwrap();
        assert!(!from_two.gap);
        assert_eq!(from_two.records.len(), 1);
        let caught_up = idx.changes_after(3, None, &k, 10).unwrap();
        assert!(!caught_up.gap && caught_up.records.is_empty());
        let limited = idx.changes_after(2, None, &k, 0).unwrap();
        assert!(limited.more);
    }

    #[test]
    fn replay_changes_after_clamps_bounds_to_authorized_kbs_and_flags_pruned_gaps() {
        let dir = tempfile::TempDir::new().unwrap();
        let idx = SqliteIndex::open(&dir.path().join("index.db")).unwrap();
        let row = |kb: &'static str, id: &'static str| NewChange {
            kb,
            id: Some(id),
            path: None,
            op: "entry.created",
            actor: "a",
            changed_layers: &[],
        };
        assert_eq!(
            idx.record_changes(&[
                row("public", "p1"),
                row("secret", "s1"),
                row("public", "p2"),
                row("secret", "s2"),
            ])
            .unwrap(),
            Some(4)
        );
        let pub_kbs = ["public".to_owned()];
        let page = idx.replay_changes_after(0, &pub_kbs, 10).unwrap();
        assert!(!page.gap && !page.more);
        assert_eq!((page.oldest_available, page.latest_seq), (1, 3));
        assert_eq!(
            page.records.iter().map(|r| r.seq).collect::<Vec<_>>(),
            vec![1, 3]
        );

        let ahead = idx.replay_changes_after(10, &pub_kbs, 10).unwrap();
        assert!(ahead.gap);
        assert_eq!((ahead.oldest_available, ahead.latest_seq), (1, 3));

        idx.conn
            .execute("DELETE FROM idx_change WHERE seq <= 2", [])
            .unwrap();
        let pruned = idx.replay_changes_after(0, &pub_kbs, 10).unwrap();
        assert!(pruned.gap);
        assert_eq!((pruned.oldest_available, pruned.latest_seq), (3, 3));

        let empty_scope = idx.replay_changes_after(1, &[], 10).unwrap();
        assert!(empty_scope.gap);
        assert_eq!(
            (empty_scope.oldest_available, empty_scope.latest_seq),
            (0, 0)
        );
    }
}
