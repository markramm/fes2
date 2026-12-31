//! The `idx_durable_claim` table: for each entry, the current state of its claim, worked out from
//! the `durable_claim` records in the entry's `.kb/meta/` ledger.
//!
//! A claim ends at a release record or at a review record written after it. Sync rewrites an
//! entry's row whenever its ledger file changes.

use crate::schema::sql::SqliteIndex;
use crate::sql_read::find_row;
use crate::sync::entry::{dt_to_sortable_ns, sql_err};
use chrono::{DateTime, Utc};
use fes2_model::{EntryId, EntryKey, FesError, MetaKind, MetaRecord};
use rusqlite::{params, params_from_iter, types::Value as SqlValue, Connection};
use serde_json::Value;
use std::collections::HashMap;

/// Projected durable-claim state for one `(kb, id)` entry derived from its active `.kb/meta/` ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedDurableClaim {
    pub kb: String,
    pub id: String,
    pub action: String,
    pub worker_id: Option<String>,
    pub run_id: Option<String>,
    pub expires_at: Option<String>,
    pub expires_at_ns: Option<i64>,
    pub claimed_ts_ns: Option<i64>,
    pub released_at_ns: Option<i64>,
    pub post_claim_transitions: Vec<String>,
}

impl IndexedDurableClaim {
    /// True when `worker` holds this claim: it was neither released nor has it expired.
    pub fn is_held_by(&self, worker: &str) -> bool {
        let now_ns = chrono::Utc::now().timestamp_nanos_opt();
        matches!(self.action.as_str(), "claimed" | "renewed")
            && self.worker_id.as_deref().map(str::trim) == Some(worker)
            && self
                .expires_at_ns
                .is_none_or(|exp| now_ns.is_none_or(|now| exp > now))
    }
}

fn parse_rfc3339_ns(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|dt| dt_to_sortable_ns(dt.with_timezone(&Utc)))
}

/// Derives the single current durable-claim projection row for `(kb, id)` from active meta records
/// (already sliced after any delete boundary and parsed byte-tolerantly).
pub(crate) fn extract_durable_claim_row(
    kb: &str,
    id: &str,
    records: &[MetaRecord],
) -> Option<IndexedDurableClaim> {
    let mut max_rel_ns: Option<i64> = None;
    let mut saw_review = false;
    let mut post_transitions: Vec<String> = Vec::new();

    for rec in records.iter().rev() {
        if let Some(dc) = rec.data.get("durable_claim").and_then(Value::as_object) {
            let action = dc.get("action").and_then(Value::as_str).unwrap_or("");
            let ts_ns = dt_to_sortable_ns(rec.ts);
            if action == "released" {
                let rel_ns = max_rel_ns.map_or(ts_ns, |m| m.max(ts_ns));
                return Some(IndexedDurableClaim {
                    kb: kb.to_owned(),
                    id: id.to_owned(),
                    action: "released".to_owned(),
                    worker_id: None,
                    run_id: None,
                    expires_at: None,
                    expires_at_ns: None,
                    claimed_ts_ns: Some(ts_ns),
                    released_at_ns: Some(rel_ns),
                    post_claim_transitions: Vec::new(),
                });
            }
            if matches!(action, "claimed" | "renewed") && !saw_review {
                let worker_id = dc
                    .get("worker_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                if let Some(worker) = worker_id {
                    let run_id = dc
                        .get("run_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let expires_at = dc
                        .get("expires_at")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    let expires_at_ns = expires_at.as_deref().and_then(parse_rfc3339_ns);
                    return Some(IndexedDurableClaim {
                        kb: kb.to_owned(),
                        id: id.to_owned(),
                        action: action.to_owned(),
                        worker_id: Some(worker),
                        run_id,
                        expires_at,
                        expires_at_ns,
                        claimed_ts_ns: Some(ts_ns),
                        released_at_ns: max_rel_ns,
                        post_claim_transitions: post_transitions,
                    });
                }
            }
            return max_rel_ns.map(|rel_ns| cleared_claim_row(kb, id, rel_ns));
        }
        if rec.kind == MetaKind::Review {
            saw_review = true;
            let ts_ns = dt_to_sortable_ns(rec.ts);
            max_rel_ns = Some(max_rel_ns.map_or(ts_ns, |m| m.max(ts_ns)));
            continue;
        }
        if let Some(to) = rec
            .data
            .get("transition")
            .and_then(Value::as_object)
            .and_then(|tr| tr.get("to"))
            .and_then(Value::as_str)
        {
            if !post_transitions.iter().any(|p| p.eq_ignore_ascii_case(to)) {
                post_transitions.push(to.to_owned());
            }
        }
    }
    max_rel_ns.map(|rel_ns| cleared_claim_row(kb, id, rel_ns))
}

fn cleared_claim_row(kb: &str, id: &str, released_at_ns: i64) -> IndexedDurableClaim {
    IndexedDurableClaim {
        kb: kb.to_owned(),
        id: id.to_owned(),
        action: "cleared".to_owned(),
        worker_id: None,
        run_id: None,
        expires_at: None,
        expires_at_ns: None,
        claimed_ts_ns: None,
        released_at_ns: Some(released_at_ns),
        post_claim_transitions: Vec::new(),
    }
}

pub(crate) fn upsert_durable_claim_for_entry(
    conn: &Connection,
    kb: &str,
    id: &str,
    records: &[MetaRecord],
) -> Result<(), FesError> {
    let Some(row) = extract_durable_claim_row(kb, id, records) else {
        return Ok(());
    };
    let post_json = (!row.post_claim_transitions.is_empty())
        .then(|| serde_json::to_string(&row.post_claim_transitions).unwrap_or_default());
    conn.execute(
        "INSERT OR REPLACE INTO idx_durable_claim (
            kb, id, action, worker_id, run_id, expires_at, expires_at_ns,
            claimed_ts_ns, released_at_ns, post_claim_transitions
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            row.kb,
            row.id,
            row.action,
            row.worker_id,
            row.run_id,
            row.expires_at,
            row.expires_at_ns,
            row.claimed_ts_ns,
            row.released_at_ns,
            post_json,
        ],
    )
    .map_err(sql_err)?;
    Ok(())
}

/// Rebuilds `idx_durable_claim` from already-indexed `idx_meta_record` rows during `< v302`
/// SQLite cache upgrades so pre-`sync_kb` reads see accurate durable claims immediately.
pub(crate) fn backfill_durable_claims_from_meta_records(conn: &Connection) -> Result<(), FesError> {
    conn.execute("DELETE FROM idx_durable_claim", [])
        .map_err(sql_err)?;
    let mut stmt = conn
        .prepare("SELECT kb, id, record_json FROM idx_meta_record ORDER BY kb ASC, id ASC, seq ASC")
        .map_err(sql_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(sql_err)?;

    let mut grouped: Vec<(String, String, Vec<MetaRecord>)> = Vec::new();
    for row in rows {
        let (kb, id, raw_json) = row.map_err(sql_err)?;
        let Ok(rec) = serde_json::from_str::<MetaRecord>(&raw_json) else {
            continue;
        };
        if let Some(last) = grouped.last_mut() {
            if last.0 == kb && last.1 == id {
                last.2.push(rec);
                continue;
            }
        }
        grouped.push((kb, id, vec![rec]));
    }
    drop(stmt);
    for (kb, id, records) in &grouped {
        upsert_durable_claim_for_entry(conn, kb, id, records)?;
    }
    Ok(())
}

pub(crate) fn reconcile_hashed_meta_owner(
    tx: &rusqlite::Transaction<'_>,
    kb: &str,
    eid: &EntryId,
) -> Result<(), FesError> {
    let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
    let prev_id: Option<String> = find_row(
        tx,
            "SELECT entry_id FROM idx_file_stat WHERE kb = ?1 AND rel_path = ?2 AND kind IN ('meta', 'corrupt_meta')",
            params![kb, &meta_rel],
            |r| r.get(0),
        )?;
    let Some(old_id) = prev_id.filter(|old| old != eid.as_str()) else {
        return Ok(());
    };
    let (id, rel) = (eid.as_str(), meta_rel.as_str());
    tx.execute(
        "UPDATE idx_file_stat SET entry_id = ?1 WHERE kb = ?2 AND rel_path = ?3",
        params![id, kb, rel],
    )
    .map_err(sql_err)?;
    tx.execute(
        "DELETE FROM idx_meta_record WHERE kb = ?1 AND id = ?2",
        params![kb, id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "UPDATE idx_meta_record SET id = ?1 WHERE kb = ?2 AND id = ?3",
        params![id, kb, &old_id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "DELETE FROM idx_durable_claim WHERE kb = ?1 AND id = ?2",
        params![kb, id],
    )
    .map_err(sql_err)?;
    tx.execute(
        "UPDATE idx_durable_claim SET id = ?1 WHERE kb = ?2 AND id = ?3",
        params![id, kb, &old_id],
    )
    .map_err(sql_err)?;
    Ok(())
}

/// Replaces `idx_meta_record` and `idx_durable_claim` rows for one dirty meta file on disk.
pub(crate) fn replace_entry_meta_and_durable_claim(
    tx: &rusqlite::Transaction<'_>,
    kb: &str,
    mf: &crate::fs_scan::DiskFileStat,
    eid_str: &str,
    warnings: &mut Vec<String>,
) -> Result<(&'static str, Vec<MetaRecord>), FesError> {
    tx.execute(
        "DELETE FROM idx_meta_record WHERE kb = ?1 AND id = ?2",
        params![kb, eid_str],
    )
    .map_err(sql_err)?;
    tx.execute(
        "DELETE FROM idx_durable_claim WHERE kb = ?1 AND id = ?2",
        params![kb, eid_str],
    )
    .map_err(sql_err)?;
    match crate::fs_scan::read_file_nofollow_to_bytes(&mf.abs_path) {
        Ok(raw) => {
            let ledger = fes2_model::parse_meta_jsonl_bytes_tolerant(&raw);
            crate::sync::links::insert_meta_records(tx, kb, eid_str, &ledger.active_records)?;
            upsert_durable_claim_for_entry(tx, kb, eid_str, &ledger.active_records)?;
            if let Some(first) = ledger.skipped_lines.first() {
                warnings.push(format!(
                    "{kb}:{}: corrupt meta ledger ({} malformed line(s); first at line {}: {})",
                    mf.rel_path,
                    ledger.skipped_lines.len(),
                    first.line_number,
                    first.error
                ));
                Ok(("corrupt_meta", ledger.active_records))
            } else {
                Ok(("meta", ledger.active_records))
            }
        }
        Err(err) => {
            warnings.push(format!(
                "{kb}:{}: unreadable meta ledger: {err}",
                mf.rel_path
            ));
            Ok(("corrupt_meta", Vec::new()))
        }
    }
}

fn map_durable_claim_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<IndexedDurableClaim> {
    let post_raw: Option<String> = r.get(9)?;
    let post_claim_transitions: Vec<String> = post_raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    Ok(IndexedDurableClaim {
        kb: r.get(0)?,
        id: r.get(1)?,
        action: r.get(2)?,
        worker_id: r.get(3)?,
        run_id: r.get(4)?,
        expires_at: r.get(5)?,
        expires_at_ns: r.get(6)?,
        claimed_ts_ns: r.get(7)?,
        released_at_ns: r.get(8)?,
        post_claim_transitions,
    })
}

impl SqliteIndex {
    /// Bulk-loads all indexed durable-claim projections for `kbs` in a single SQLite query.
    pub fn list_durable_claims_for_kbs(
        &self,
        kbs: &[&str],
    ) -> Result<HashMap<EntryKey, IndexedDurableClaim>, FesError> {
        if kbs.is_empty() {
            return Ok(HashMap::new());
        }
        let ph = vec!["?"; kbs.len()].join(", ");
        let sql = format!(
            "SELECT kb, id, action, worker_id, run_id, expires_at, expires_at_ns,
                    claimed_ts_ns, released_at_ns, post_claim_transitions
             FROM idx_durable_claim
             WHERE kb IN ({ph})"
        );
        let args: Vec<SqlValue> = kbs
            .iter()
            .map(|s| SqlValue::Text((*s).to_owned()))
            .collect();
        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), map_durable_claim_row)
            .map_err(sql_err)?;
        let mut out = HashMap::new();
        for item in rows {
            let row = item.map_err(sql_err)?;
            out.insert(EntryKey::new(row.kb.clone(), row.id.clone()), row);
        }
        Ok(out)
    }

    /// Point-lookup of the indexed durable-claim projection for `(kb, id)`.
    pub fn get_durable_claim(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Option<IndexedDurableClaim>, FesError> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT kb, id, action, worker_id, run_id, expires_at, expires_at_ns,
                        claimed_ts_ns, released_at_ns, post_claim_transitions
                 FROM idx_durable_claim
                 WHERE kb = ?1 AND id = ?2",
            )
            .map_err(sql_err)?;
        let mut rows = stmt
            .query_map(params![kb, id], map_durable_claim_row)
            .map_err(sql_err)?;
        match rows.next() {
            Some(row) => Ok(Some(row.map_err(sql_err)?)),
            None => Ok(None),
        }
    }
}

pub(crate) fn append_durable_claim_dump_lines(
    conn: &Connection,
    lines: &mut Vec<String>,
) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare(
            "SELECT kb, id, action, COALESCE(worker_id,''), COALESCE(run_id,''),
                    COALESCE(expires_at,''), COALESCE(CAST(released_at_ns AS TEXT),''),
                    COALESCE(post_claim_transitions,'')
             FROM idx_durable_claim
             ORDER BY kb, id",
        )
        .map_err(sql_err)?;
    for item in stmt
        .query_map([], |r| {
            Ok(format!(
                "DURABLE_CLAIM|{}|{}|{}|w={}|r={}|exp={}|rel={}|tr={}",
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
            ))
        })
        .map_err(sql_err)?
    {
        lines.push(item.map_err(sql_err)?);
    }
    Ok(())
}
