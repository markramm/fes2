//! Reads of indexed `.kb/meta/` records: the most recent records across KBs, and one entry's
//! records in ledger order.

use crate::schema::sql::SqliteIndex;
use crate::sync::entry::{dt_to_sortable_ns, sql_err};
use chrono::{DateTime, Utc};
use fes2_model::{FesError, MetaRecord, PulseEvent};
use rusqlite::{params_from_iter, types::Value as SqlValue};

impl SqliteIndex {
    /// Queries recent `.kb/meta/*.jsonl` records directly from the indexed `idx_meta_record` table,
    /// joining `idx_entry` so only non-orphan entries in `kbs` are included.
    /// Applies `ORDER BY ts_ns DESC` strictly before `LIMIT`.
    pub fn query_recent_meta_records(
        &self,
        kbs: &[String],
        since: Option<DateTime<Utc>>,
        limit: usize,
    ) -> Result<Vec<PulseEvent>, FesError> {
        if kbs.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; kbs.len()].join(", ");
        let mut args: Vec<SqlValue> = kbs.iter().cloned().map(SqlValue::Text).collect();
        let mut sql = format!(
            "SELECT m.kb, m.id, m.record_json
             FROM idx_meta_record m
             JOIN idx_entry e ON e.kb = m.kb AND e.id = m.id
             WHERE m.kb IN ({placeholders})"
        );
        if let Some(dt) = since {
            sql.push_str(" AND m.ts_ns >= ?");
            args.push(SqlValue::Integer(dt_to_sortable_ns(dt)));
        }
        sql.push_str(" ORDER BY m.ts_ns DESC, m.kb ASC, m.id ASC, m.seq ASC");
        if limit > 0 {
            sql.push_str(" LIMIT ?");
            args.push(SqlValue::Integer(i64::try_from(limit).unwrap_or(i64::MAX)));
        }

        let mut stmt = self.conn.prepare(&sql).map_err(sql_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(sql_err)?;

        let mut events = Vec::new();
        for row in rows {
            let (kb, id, record_json) = row.map_err(sql_err)?;
            let Ok(record) = serde_json::from_str::<MetaRecord>(&record_json) else {
                continue;
            };
            if let Some(dt) = since {
                if record.ts < dt {
                    continue;
                }
            }
            let entry_ref = format!("{kb}:{id}");
            events.push(PulseEvent {
                kb,
                id,
                entry_ref,
                record,
            });
        }
        Ok(events)
    }

    /// Returns active indexed meta records for `(kb, id)` ordered by ledger sequence (`seq ASC`).
    pub fn list_meta_records_for_entry(
        &self,
        kb: &str,
        id: &str,
    ) -> Result<Vec<MetaRecord>, FesError> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT record_json FROM idx_meta_record
                 WHERE kb = ?1 AND id = ?2
                 ORDER BY seq ASC",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map(rusqlite::params![kb, id], |r| r.get::<_, String>(0))
            .map_err(sql_err)?;
        let mut out = Vec::new();
        for row in rows {
            let json = row.map_err(sql_err)?;
            if let Ok(rec) = serde_json::from_str::<MetaRecord>(&json) {
                out.push(rec);
            }
        }
        Ok(out)
    }
}
