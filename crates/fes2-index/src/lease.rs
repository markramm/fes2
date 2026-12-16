use crate::schema_sql::SqliteIndex;
use crate::sync_entry::sql_err;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use fes2_model::{ErrorCode, FesError, LeaseRecord};
use rusqlite::{params, OptionalExtension, Row, TransactionBehavior};

const MAX_LEASE_TTL_SECS: u64 = 365 * 24 * 3600;

fn compute_lease_expiry(now: DateTime<Utc>, ttl_secs: u64) -> Result<DateTime<Utc>, FesError> {
    let clamped = ttl_secs.max(1);
    if clamped > MAX_LEASE_TTL_SECS {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} exceeds maximum {MAX_LEASE_TTL_SECS}s"),
        ));
    }
    let ttl_i64 = i64::try_from(clamped).map_err(|_| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} out of range"),
        )
    })?;
    let delta = Duration::try_seconds(ttl_i64).ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} out of range"),
        )
    })?;
    now.checked_add_signed(delta).ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("lease ttl_secs {ttl_secs} overflowed timestamp"),
        )
    })
}

fn parse_ts(raw: &str) -> Result<DateTime<Utc>, FesError> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| {
            FesError::new(
                ErrorCode::IndexError,
                format!("invalid lease timestamp '{raw}': {e}"),
            )
        })
}

fn fmt_ts(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn row_to_lease(row: &Row<'_>) -> rusqlite::Result<(LeaseRecord, bool)> {
    let kb: String = row.get(0)?;
    let id: String = row.get(1)?;
    let worker_id: String = row.get(2)?;
    let run_id: Option<String> = row.get(3)?;
    let claimed_raw: String = row.get(4)?;
    let hb_raw: String = row.get(5)?;
    let exp_raw: String = row.get(6)?;
    let Ok(claimed_at) = DateTime::parse_from_rfc3339(&claimed_raw).map(|d| d.with_timezone(&Utc))
    else {
        return Err(rusqlite::Error::InvalidColumnType(
            4,
            "claimed_at".to_owned(),
            rusqlite::types::Type::Text,
        ));
    };
    let Ok(heartbeat_at) = DateTime::parse_from_rfc3339(&hb_raw).map(|d| d.with_timezone(&Utc))
    else {
        return Err(rusqlite::Error::InvalidColumnType(
            5,
            "heartbeat_at".to_owned(),
            rusqlite::types::Type::Text,
        ));
    };
    let Ok(expires_at) = DateTime::parse_from_rfc3339(&exp_raw).map(|d| d.with_timezone(&Utc))
    else {
        return Err(rusqlite::Error::InvalidColumnType(
            6,
            "expires_at".to_owned(),
            rusqlite::types::Type::Text,
        ));
    };
    let expired = expires_at <= Utc::now();
    Ok((
        LeaseRecord {
            kb,
            id,
            worker_id,
            run_id,
            claimed_at,
            heartbeat_at,
            expires_at,
        },
        expired,
    ))
}

fn fetch_lease_in_tx(
    tx: &rusqlite::Transaction<'_>,
    kb: &str,
    id: &str,
) -> Result<Option<(LeaseRecord, bool)>, FesError> {
    tx.query_row(
        "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
         FROM idx_lease WHERE kb = ?1 AND id = ?2",
        params![kb, id],
        row_to_lease,
    )
    .optional()
    .map_err(sql_err)
}

struct ClaimLeaseArgs<'a> {
    kb: &'a str,
    id: &'a str,
    worker_id: &'a str,
    run_id: Option<&'a str>,
    ttl_secs: u64,
    allow_same_worker_renewal: bool,
}

impl SqliteIndex {
    /// Atomically acquires (or renews for the same worker) a WAL lease on `(kb, id)`.
    pub fn claim_lease(
        &mut self,
        kb: &str,
        id: &str,
        worker_id: &str,
        run_id: Option<&str>,
        ttl_secs: u64,
    ) -> Result<LeaseRecord, FesError> {
        self.claim_lease_inner(ClaimLeaseArgs {
            kb,
            id,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal: true,
        })
    }

    /// Atomically acquires a WAL lease on `(kb, id)` only if no non-expired lease exists (for `pull-next`).
    pub fn claim_lease_if_unleased(
        &mut self,
        kb: &str,
        id: &str,
        worker_id: &str,
        run_id: Option<&str>,
        ttl_secs: u64,
    ) -> Result<LeaseRecord, FesError> {
        self.claim_lease_inner(ClaimLeaseArgs {
            kb,
            id,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal: false,
        })
    }

    fn claim_lease_inner(&mut self, args: ClaimLeaseArgs<'_>) -> Result<LeaseRecord, FesError> {
        let ClaimLeaseArgs {
            kb,
            id,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal,
        } = args;
        let now = Utc::now();
        let expires = compute_lease_expiry(now, ttl_secs)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;

        let existing = fetch_lease_in_tx(&tx, kb, id)?;
        let claimed_at = match existing {
            Some((rec, false)) if !allow_same_worker_renewal || rec.worker_id != worker_id => {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "entry '{kb}:{id}' is currently leased by '{}' until {}",
                        rec.worker_id,
                        fmt_ts(rec.expires_at)
                    ),
                ));
            }
            Some((rec, false)) => rec.claimed_at,
            Some((_, true)) | None => {
                tx.execute(
                    "DELETE FROM idx_lease WHERE kb = ?1 AND id = ?2",
                    params![kb, id],
                )
                .map_err(sql_err)?;
                now
            }
        };

        let claimed_str = fmt_ts(claimed_at);
        let now_str = fmt_ts(now);
        let exp_str = fmt_ts(expires);
        tx.execute(
            "INSERT OR REPLACE INTO idx_lease (kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![kb, id, worker_id, run_id, claimed_str, now_str, exp_str],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;

        Ok(LeaseRecord {
            kb: kb.to_owned(),
            id: id.to_owned(),
            worker_id: worker_id.to_owned(),
            run_id: run_id.map(str::to_owned),
            claimed_at: parse_ts(&claimed_str)?,
            heartbeat_at: now,
            expires_at: expires,
        })
    }

    pub fn heartbeat_lease(
        &mut self,
        kb: &str,
        id: &str,
        worker_id: &str,
        ttl_secs: u64,
    ) -> Result<LeaseRecord, FesError> {
        let now = Utc::now();
        let expires = compute_lease_expiry(now, ttl_secs)?;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;

        let Some((mut rec, expired)) = fetch_lease_in_tx(&tx, kb, id)? else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("no active lease found for '{kb}:{id}'"),
            ));
        };
        if expired {
            tx.execute(
                "DELETE FROM idx_lease WHERE kb = ?1 AND id = ?2",
                params![kb, id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("lease for '{kb}:{id}' has already expired"),
            ));
        }
        if rec.worker_id != worker_id {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "lease for '{kb}:{id}' is held by '{}', not '{worker_id}'",
                    rec.worker_id
                ),
            ));
        }

        tx.execute(
            "UPDATE idx_lease SET heartbeat_at = ?3, expires_at = ?4 WHERE kb = ?1 AND id = ?2",
            params![kb, id, fmt_ts(now), fmt_ts(expires)],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        rec.heartbeat_at = now;
        rec.expires_at = expires;
        Ok(rec)
    }

    pub fn release_lease(
        &mut self,
        kb: &str,
        id: &str,
        worker_id_opt: Option<&str>,
    ) -> Result<bool, FesError> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;
        let Some((rec, expired)) = fetch_lease_in_tx(&tx, kb, id)? else {
            return Ok(false);
        };
        if !expired {
            if let Some(expected) = worker_id_opt {
                if rec.worker_id != expected {
                    return Err(FesError::new(
                        ErrorCode::LeaseHeld,
                        format!(
                            "cannot release lease on '{kb}:{id}': held by '{}', not '{expected}'",
                            rec.worker_id
                        ),
                    ));
                }
            }
        }
        let changed = tx
            .execute(
                "DELETE FROM idx_lease WHERE kb = ?1 AND id = ?2",
                params![kb, id],
            )
            .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        Ok(changed > 0)
    }

    pub fn active_lease_for(&self, kb: &str, id: &str) -> Result<Option<LeaseRecord>, FesError> {
        let row_opt = self
            .conn
            .query_row(
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
                 FROM idx_lease WHERE kb = ?1 AND id = ?2",
                params![kb, id],
                row_to_lease,
            )
            .optional()
            .map_err(sql_err)?;
        Ok(row_opt.and_then(|(rec, expired)| (!expired).then_some(rec)))
    }

    pub fn list_active_leases(&self, kb_opt: Option<&str>) -> Result<Vec<LeaseRecord>, FesError> {
        let (sql, param_kb): (&str, Vec<String>) = match kb_opt {
            Some(kb) => (
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
                 FROM idx_lease WHERE kb = ?1 ORDER BY kb, id",
                vec![kb.to_owned()],
            ),
            None => (
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
                 FROM idx_lease ORDER BY kb, id",
                Vec::new(),
            ),
        };
        let mut stmt = self.conn.prepare(sql).map_err(sql_err)?;
        let rows = if let Some(kb) = param_kb.first() {
            stmt.query_map(params![kb], row_to_lease).map_err(sql_err)?
        } else {
            stmt.query_map([], row_to_lease).map_err(sql_err)?
        };
        let mut out = Vec::new();
        for item in rows {
            let (rec, expired) = item.map_err(sql_err)?;
            if !expired {
                out.push(rec);
            }
        }
        Ok(out)
    }
}
