//! Leases on queue entries: claim, heartbeat, release and list.
//!
//! A lease records which worker holds an entry and when the hold expires; an expired lease counts
//! as absent. Leases are keyed by KB root and entry id, and are stored apart from the per-KB index
//! (in `leases.db` for an index on disk).

use crate::schema::sql::SqliteIndex;
use crate::sync::entry::sql_err;
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use fes2_model::{
    param_bounds::validate_lease_ttl_secs, ErrorCode, FesError, LeaseRecord, LeaseScope,
};
use rusqlite::{params, OptionalExtension, Row, TransactionBehavior};

/// Canonical lease identity keying active leases by canonical KB root hash + entry ID.
#[derive(Debug, Clone, Copy)]
pub struct LeaseKey<'a> {
    pub kb_root_key: &'a str,
    pub kb: &'a str,
    pub id: &'a str,
}

/// Result of acquiring or idempotently renewing a WAL lease.
#[derive(Debug, Clone)]
pub struct ClaimLeaseOutcome {
    pub lease: LeaseRecord,
    pub renewed: bool,
}

fn compute_lease_expiry(now: DateTime<Utc>, ttl_secs: u64) -> Result<DateTime<Utc>, FesError> {
    let valid_ttl = validate_lease_ttl_secs(ttl_secs)?;
    let ttl_i64 = i64::try_from(valid_ttl).map_err(|_| {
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
            scope: LeaseScope::default(),
        },
        expired,
    ))
}

fn fetch_lease_in_tx(
    tx: &rusqlite::Transaction<'_>,
    key: &LeaseKey<'_>,
) -> Result<Option<(LeaseRecord, bool)>, FesError> {
    tx.query_row(
        "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
         FROM idx_lease WHERE kb_root_key = ?1 AND id = ?2",
        params![key.kb_root_key, key.id],
        row_to_lease,
    )
    .optional()
    .map_err(sql_err)
}

/// One lease row of a worker, from `SqliteIndex::leases_held_on`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldLease {
    pub kb_root_key: String,
    /// The name of the KB when it was claimed. Git worktrees of one repository share a root key, so
    /// only this tells them apart.
    pub kb: String,
    pub expired: bool,
}

struct ClaimLeaseArgs<'a> {
    key: LeaseKey<'a>,
    worker_id: &'a str,
    run_id: Option<&'a str>,
    ttl_secs: u64,
    allow_same_worker_renewal: bool,
}

impl SqliteIndex {
    /// Atomically acquires (or idempotently renews for the same worker) a WAL lease keyed by canonical KB root.
    pub fn claim_lease(
        &mut self,
        key: &LeaseKey<'_>,
        worker_id: &str,
        run_id: Option<&str>,
        ttl_secs: u64,
    ) -> Result<ClaimLeaseOutcome, FesError> {
        self.claim_lease_inner(ClaimLeaseArgs {
            key: *key,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal: true,
        })
    }

    /// Atomically acquires a WAL lease only if no non-expired lease exists (for `pull-next`).
    pub fn claim_lease_if_unleased(
        &mut self,
        key: &LeaseKey<'_>,
        worker_id: &str,
        run_id: Option<&str>,
        ttl_secs: u64,
    ) -> Result<LeaseRecord, FesError> {
        self.claim_lease_inner(ClaimLeaseArgs {
            key: *key,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal: false,
        })
        .map(|out| out.lease)
    }

    fn claim_lease_inner(
        &mut self,
        args: ClaimLeaseArgs<'_>,
    ) -> Result<ClaimLeaseOutcome, FesError> {
        let ClaimLeaseArgs {
            key,
            worker_id,
            run_id,
            ttl_secs,
            allow_same_worker_renewal,
        } = args;
        let now = Utc::now();
        let expires = compute_lease_expiry(now, ttl_secs)?;
        let tx = self
            .lease_conn_mut()?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;

        let existing = fetch_lease_in_tx(&tx, &key)?;
        let (claimed_at, effective_run_id, renewed) = match existing {
            Some((rec, false)) if !allow_same_worker_renewal || rec.worker_id != worker_id => {
                return Err(FesError::new(
                    ErrorCode::LeaseHeld,
                    format!(
                        "entry '{}:{}' is currently leased by '{}' until {}",
                        key.kb,
                        key.id,
                        rec.worker_id,
                        fmt_ts(rec.expires_at)
                    ),
                )
                .with_suggestion(format!(
                    "Active lease is held by '{}'. Pass `--worker {}` to renew as that worker, wait for expiry, or run `fes queue release {}:{} --force` to take over.",
                    rec.worker_id, rec.worker_id, key.kb, key.id
                )));
            }
            Some((rec, false)) => (
                rec.claimed_at,
                run_id.map(str::to_owned).or(rec.run_id),
                true,
            ),
            Some((_, true)) | None => {
                tx.execute(
                    "DELETE FROM idx_lease WHERE kb_root_key = ?1 AND id = ?2",
                    params![key.kb_root_key, key.id],
                )
                .map_err(sql_err)?;
                (now, run_id.map(str::to_owned), false)
            }
        };

        let claimed_str = fmt_ts(claimed_at);
        let now_str = fmt_ts(now);
        let exp_str = fmt_ts(expires);
        tx.execute(
            "INSERT OR REPLACE INTO idx_lease
             (kb_root_key, kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                key.kb_root_key,
                key.kb,
                key.id,
                worker_id,
                effective_run_id.as_deref(),
                claimed_str,
                now_str,
                exp_str
            ],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;

        Ok(ClaimLeaseOutcome {
            lease: LeaseRecord {
                kb: key.kb.to_owned(),
                id: key.id.to_owned(),
                worker_id: worker_id.to_owned(),
                run_id: effective_run_id,
                claimed_at: parse_ts(&claimed_str)?,
                heartbeat_at: now,
                expires_at: expires,
                scope: LeaseScope::default(),
            },
            renewed,
        })
    }

    pub fn heartbeat_lease(
        &mut self,
        key: &LeaseKey<'_>,
        worker_id: &str,
        ttl_secs: u64,
    ) -> Result<LeaseRecord, FesError> {
        let now = Utc::now();
        let expires = compute_lease_expiry(now, ttl_secs)?;
        let tx = self
            .lease_conn_mut()?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;

        let Some((mut rec, expired)) = fetch_lease_in_tx(&tx, key)? else {
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("no active lease found for '{}:{}'", key.kb, key.id),
            ));
        };
        if expired {
            tx.execute(
                "DELETE FROM idx_lease WHERE kb_root_key = ?1 AND id = ?2",
                params![key.kb_root_key, key.id],
            )
            .map_err(sql_err)?;
            tx.commit().map_err(sql_err)?;
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!("lease for '{}:{}' has already expired", key.kb, key.id),
            ));
        }
        if rec.worker_id != worker_id {
            return Err(FesError::new(
                ErrorCode::LeaseHeld,
                format!(
                    "lease for '{}:{}' is held by '{}', not '{worker_id}'",
                    key.kb, key.id, rec.worker_id
                ),
            )
            .with_suggestion(format!(
                "Active lease is held by '{}'. Pass `--worker {}` to heartbeat as that worker, or run `fes queue release {}:{} --force`.",
                rec.worker_id, rec.worker_id, key.kb, key.id
            )));
        }

        tx.execute(
            "UPDATE idx_lease SET heartbeat_at = ?3, expires_at = ?4
             WHERE kb_root_key = ?1 AND id = ?2",
            params![key.kb_root_key, key.id, fmt_ts(now), fmt_ts(expires)],
        )
        .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        rec.kb = key.kb.to_owned();
        rec.heartbeat_at = now;
        rec.expires_at = expires;
        Ok(rec)
    }

    pub fn release_lease(
        &mut self,
        key: &LeaseKey<'_>,
        worker_id_opt: Option<&str>,
    ) -> Result<bool, FesError> {
        let tx = self
            .lease_conn_mut()?
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(sql_err)?;
        let Some((rec, expired)) = fetch_lease_in_tx(&tx, key)? else {
            return Ok(false);
        };
        if !expired {
            if let Some(expected) = worker_id_opt {
                if rec.worker_id != expected {
                    return Err(FesError::new(
                        ErrorCode::LeaseHeld,
                        format!(
                            "cannot release lease on '{}:{}': held by '{}', not '{expected}'",
                            key.kb, key.id, rec.worker_id
                        ),
                    )
                    .with_suggestion(format!(
                        "Active lease is held by '{}'. Pass `--worker {}` to release as that worker, or `--force` to override.",
                        rec.worker_id, rec.worker_id
                    )));
                }
            }
        }
        let changed = tx
            .execute(
                "DELETE FROM idx_lease WHERE kb_root_key = ?1 AND id = ?2",
                params![key.kb_root_key, key.id],
            )
            .map_err(sql_err)?;
        tx.commit().map_err(sql_err)?;
        Ok(changed > 0)
    }

    pub fn active_lease_for(&self, key: &LeaseKey<'_>) -> Result<Option<LeaseRecord>, FesError> {
        let Some(conn) = self.lease_conn_ref()? else {
            return Ok(None);
        };
        let row_opt = conn
            .query_row(
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
                 FROM idx_lease WHERE kb_root_key = ?1 AND id = ?2",
                params![key.kb_root_key, key.id],
                row_to_lease,
            )
            .optional()
            .map_err(sql_err)?;
        Ok(row_opt.and_then(|(mut rec, expired)| {
            if expired {
                None
            } else {
                rec.kb = key.kb.to_owned();
                Some(rec)
            }
        }))
    }

    /// Every lease row `worker_id` has on `id`, in any KB and library, expired ones included.
    pub fn leases_held_on(&self, id: &str, worker_id: &str) -> Result<Vec<HeldLease>, FesError> {
        let Some(conn) = self.lease_conn_ref()? else {
            return Ok(Vec::new());
        };
        let mut stmt = conn
            .prepare(
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at, kb_root_key
                 FROM idx_lease WHERE id = ?1 AND worker_id = ?2",
            )
            .map_err(sql_err)?;
        let rows = stmt
            .query_map(params![id, worker_id], |row| {
                let (lease, expired) = row_to_lease(row)?;
                Ok(HeldLease {
                    kb_root_key: row.get(7)?,
                    kb: lease.kb,
                    expired,
                })
            })
            .map_err(sql_err)?;
        rows.collect::<Result<_, _>>().map_err(sql_err)
    }

    /// Lists all active leases matching the given `(kb_root_key, local_kb_name)` pairs,
    /// rewriting `LeaseRecord.kb` to the caller's local KB alias.
    pub fn list_active_leases_for_roots(
        &self,
        kb_roots: &[(&str, &str)],
    ) -> Result<Vec<LeaseRecord>, FesError> {
        let Some(conn) = self.lease_conn_ref()? else {
            return Ok(Vec::new());
        };
        let mut stmt = conn
            .prepare(
                "SELECT kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at
                 FROM idx_lease WHERE kb_root_key = ?1 ORDER BY id",
            )
            .map_err(sql_err)?;
        let mut out = Vec::new();
        for &(root_key, local_kb) in kb_roots {
            let rows = stmt
                .query_map(params![root_key], row_to_lease)
                .map_err(sql_err)?;
            for item in rows {
                let (mut rec, expired) = item.map_err(sql_err)?;
                if !expired {
                    rec.kb = local_kb.to_owned();
                    out.push(rec);
                }
            }
        }
        out.sort_by(|a, b| a.kb.cmp(&b.kb).then_with(|| a.id.cmp(&b.id)));
        Ok(out)
    }
}
