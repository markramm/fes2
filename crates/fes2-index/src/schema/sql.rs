//! `SqliteIndex`, the handle every other module works through. Opening one creates or upgrades the
//! index tables, turns on WAL mode, and attaches the lease database `leases.db` unless the caller
//! asks to leave it closed.

use crate::recover::{index_file_id, IndexFileId};
use crate::schema::ddl::SCHEMA_DDL;
use crate::schema::upgrade::{
    apply_legacy_schema_upgrades, ensure_lease_schema_upgraded, ensure_location_rtree_upgraded,
    expected_index_schema_version, future_index_schema_error, future_lease_schema_error,
    has_rtree_conn, read_user_version, LEASE_TABLE_DDL,
};
use fes2_model::{ErrorCode, FesError, LEASE_SCHEMA_VERSION};
use rusqlite::{Connection, TransactionBehavior};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) enum LeaseStore {
    /// Separate shared SQLite lease DB (`<cache_dir>/leases.db`).
    External(Connection),
    /// In-memory index storing `idx_lease` inside `self.conn`.
    Embedded,
    /// No lease DB attached (read-only when `leases.db` is absent, or opened without leases).
    Disabled,
    /// `leases.db` exists on disk with an incompatible schema version; error deferred until lease access.
    Unavailable(FesError),
}

pub struct SqliteIndex {
    pub(crate) conn: Connection,
    pub(crate) lease_store: LeaseStore,
    pub(crate) read_only: bool,
    write_tx_count: usize,
    /// The file opened, or `None` in memory (see `recover.rs`).
    pub(crate) file_id: Option<IndexFileId>,
    pub(crate) known_library_kbs: BTreeSet<String>,
    /// While a request runs, the changes sync finds wait here to be told apart from the
    /// request's own (see `changes.rs`).
    pub(crate) request_changes: Option<Vec<crate::changes::FoundChange>>,
}
impl SqliteIndex {
    pub fn open(db_path: &Path) -> Result<Self, FesError> {
        Self::open_with_lease_mode(db_path, true)
    }

    /// Opens or initializes the SQLite index without opening, creating, or upgrading `leases.db`.
    ///
    /// Used by read-only and metadata commands that do not inspect lease state so an older binary
    /// can still serve them when another binary has upgraded `leases.db` to a newer schema version.
    pub fn open_without_leases(db_path: &Path) -> Result<Self, FesError> {
        Self::open_with_lease_mode(db_path, false)
    }

    /// Opens the index, and again if another process moved a damaged one aside meanwhile: SQLite
    /// finds the `-wal` file by name, so the old database would write into the new one's log.
    fn open_with_lease_mode(db_path: &Path, open_leases: bool) -> Result<Self, FesError> {
        const MAX_ATTEMPTS: usize = 5;
        for _ in 0..MAX_ATTEMPTS {
            let before = index_file_id(db_path);
            let mut index = Self::open_file(db_path, open_leases)?;
            index.file_id = index_file_id(db_path);
            if before.is_none() || before == index.file_id {
                return Ok(index);
            }
        }
        Err(FesError::new(
            ErrorCode::IndexError,
            format!(
                "SQLite index '{}' was replaced each time it was opened",
                db_path.display()
            ),
        ))
    }

    fn open_file(db_path: &Path, open_leases: bool) -> Result<Self, FesError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed to create cache dir '{}': {err}", parent.display()),
                )
                .with_suggestion(
                    "Set FES2_CACHE_DIR to a writable shared cache directory so all agents share one lease database.",
                )
            })?;
        }
        let conn = Connection::open(db_path).map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to open SQLite index '{}': {err}", db_path.display()),
            )
            .with_suggestion(
                "Verify cache directory permissions or set FES2_CACHE_DIR to a writable shared cache directory.",
            )
        })?;
        let lease_store = if open_leases {
            match db_path.parent() {
                Some(parent) => {
                    LeaseStore::External(open_shared_lease_conn(&parent.join("leases.db"))?)
                }
                None => LeaseStore::Disabled,
            }
        } else {
            LeaseStore::Disabled
        };
        Self::init_conn(conn, lease_store)
    }

    pub fn open_in_memory() -> Result<Self, FesError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to open in-memory SQLite index: {err}"),
            )
        })?;
        Self::init_conn(conn, LeaseStore::Embedded)
    }

    fn init_conn(mut conn: Connection, lease_store: LeaseStore) -> Result<Self, FesError> {
        conn.execute_batch("PRAGMA busy_timeout = 10000; PRAGMA synchronous = NORMAL;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to set SQLite connection pragmas: {err}"),
                )
            })?;
        let has_rtree = has_rtree_conn(&conn);
        let expected_ver = expected_index_schema_version(has_rtree);
        let current_ver = read_user_version(&conn)?;
        if current_ver > expected_ver {
            return Err(future_index_schema_error(current_ver, expected_ver));
        }
        if current_ver == expected_ver {
            return Ok(Self {
                conn,
                lease_store,
                read_only: false,
                write_tx_count: 0,
                file_id: None,
                known_library_kbs: BTreeSet::new(),
                request_changes: None,
            });
        }

        enable_wal_mode(&conn)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to begin SQLite schema init tx: {err}"),
                )
            })?;
        let tx_ver = read_user_version(&tx)?;
        if tx_ver > expected_ver {
            return Err(future_index_schema_error(tx_ver, expected_ver));
        }
        if tx_ver != expected_ver {
            apply_schema_and_upgrades(&tx, has_rtree, expected_ver)?;
        }
        tx.commit().map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to commit SQLite schema init tx: {err}"),
            )
        })?;
        Ok(Self {
            conn,
            lease_store,
            read_only: false,
            write_tx_count: 0,
            file_id: None,
            known_library_kbs: BTreeSet::new(),
            request_changes: None,
        })
    }

    /// Registers all KB names belonging to the active library (including out-of-scope or
    /// unreadable KBs) so index-time verification projection blocks cross-KB self-citations
    /// consistently with write-time policy without false-positiving on external citation schemes.
    pub fn set_known_library_kbs<I, S>(&mut self, kbs: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.known_library_kbs = kbs.into_iter().map(Into::into).collect();
    }

    pub(crate) fn from_read_only_conns(conn: Connection, lease_store: LeaseStore) -> Self {
        Self {
            conn,
            lease_store,
            read_only: true,
            write_tx_count: 0,
            file_id: None,
            known_library_kbs: BTreeSet::new(),
            request_changes: None,
        }
    }

    pub fn has_rtree_support(&self) -> bool {
        has_rtree_conn(&self.conn)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub(crate) fn lease_conn_ref(&self) -> Result<Option<&Connection>, FesError> {
        match &self.lease_store {
            LeaseStore::External(lc) => Ok(Some(lc)),
            LeaseStore::Embedded => Ok(Some(&self.conn)),
            LeaseStore::Disabled => Ok(None),
            LeaseStore::Unavailable(err) => Err(err.clone()),
        }
    }

    pub(crate) fn lease_conn_mut(&mut self) -> Result<&mut Connection, FesError> {
        match &mut self.lease_store {
            LeaseStore::External(lc) => Ok(lc),
            LeaseStore::Embedded => Ok(&mut self.conn),
            LeaseStore::Disabled => Err(FesError::new(
                ErrorCode::IndexError,
                "cannot mutate leases on a SQLite index without a lease DB",
            )),
            LeaseStore::Unavailable(err) => Err(err.clone()),
        }
    }

    /// Number of `BEGIN IMMEDIATE` write transactions opened by `sync_kb` on this handle.
    pub fn write_tx_count(&self) -> usize {
        self.write_tx_count
    }

    pub(crate) fn record_write_tx(&mut self) {
        self.write_tx_count += 1;
    }

    /// Checkpoints and truncates `.db-wal` after large bulk syncs so disk footprint stays compact
    /// and subsequent short-lived CLI processes open `.db` without scanning a giant WAL.
    pub fn checkpoint_wal(&self) {
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        if let LeaseStore::External(lc) = &self.lease_store {
            let _ = lc.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
    }
}

fn is_sqlite_busy(err: &rusqlite::Error) -> bool {
    if let rusqlite::Error::SqliteFailure(ffi, _) = err {
        return ffi.code == rusqlite::ErrorCode::DatabaseBusy
            || ffi.code == rusqlite::ErrorCode::DatabaseLocked;
    }
    false
}

/// Switches a legacy/fresh rollback-journal DB to WAL mode, retrying SQLite's
/// SHARED->EXCLUSIVE deadlock-avoidance `SQLITE_BUSY` when multiple processes
/// open an uninitialized DB simultaneously.
fn enable_wal_mode(conn: &Connection) -> Result<(), FesError> {
    const MAX_ATTEMPTS: u64 = 50;
    for attempt in 0..MAX_ATTEMPTS {
        if let Ok(mode) = conn.query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0)) {
            if mode.eq_ignore_ascii_case("wal") || mode.eq_ignore_ascii_case("memory") {
                return Ok(());
            }
        }
        match conn.execute_batch("PRAGMA journal_mode = WAL;") {
            Ok(()) => return Ok(()),
            Err(err) if is_sqlite_busy(&err) && attempt + 1 < MAX_ATTEMPTS => {
                let backoff_ms = 5 + ((attempt + 1) * 5).min(100);
                std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
            }
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to set SQLite WAL pragma: {err}"),
                ));
            }
        }
    }
    Err(FesError::new(
        ErrorCode::IndexError,
        "failed to set SQLite WAL pragma after busy retries",
    ))
}

fn open_shared_lease_conn(lease_db_path: &Path) -> Result<Connection, FesError> {
    let mut conn = Connection::open(lease_db_path).map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!(
                "failed to open shared SQLite lease DB '{}': {err}",
                lease_db_path.display()
            ),
        )
        .with_suggestion(
            "Verify cache directory permissions or set FES2_CACHE_DIR to a writable shared cache directory.",
        )
    })?;
    conn.execute_batch("PRAGMA busy_timeout = 10000; PRAGMA synchronous = NORMAL;")
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to set SQLite pragmas on lease DB: {err}"),
            )
        })?;
    let lease_ver = read_user_version(&conn)?;
    if lease_ver > LEASE_SCHEMA_VERSION {
        return Err(future_lease_schema_error(lease_ver, LEASE_SCHEMA_VERSION));
    }
    if lease_ver == LEASE_SCHEMA_VERSION {
        return Ok(conn);
    }
    enable_wal_mode(&conn)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to begin lease schema init tx: {err}"),
            )
        })?;
    let tx_ver = read_user_version(&tx)?;
    if tx_ver > LEASE_SCHEMA_VERSION {
        return Err(future_lease_schema_error(tx_ver, LEASE_SCHEMA_VERSION));
    }
    if tx_ver != LEASE_SCHEMA_VERSION {
        tx.execute_batch(LEASE_TABLE_DDL).map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to initialize shared lease schema: {err}"),
            )
        })?;
        ensure_lease_schema_upgraded(&tx)?;
        // v2 changed kb_root_key for Git repos/worktrees to git-common-dir:<common>\0<rel>;
        // drop short-lived old-key rows on upgrade from v1.
        if tx_ver == 1 {
            tx.execute_batch("DELETE FROM idx_lease;").map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed clearing legacy v1 lease rows on upgrade: {err}"),
                )
            })?;
        }
        tx.execute_batch(&format!("PRAGMA user_version = {LEASE_SCHEMA_VERSION};"))
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to stamp lease DB user_version: {err}"),
                )
            })?;
    }
    tx.commit().map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed to commit lease schema init tx: {err}"),
        )
    })?;
    Ok(conn)
}

fn apply_schema_and_upgrades(
    conn: &Connection,
    has_rtree: bool,
    expected_ver: i64,
) -> Result<(), FesError> {
    conn.execute_batch(SCHEMA_DDL).map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed to initialize SQLite index schema: {err}"),
        )
    })?;
    apply_legacy_schema_upgrades(conn)?;
    if has_rtree {
        ensure_location_rtree_upgraded(conn)?;
    }
    conn.execute_batch(&format!("PRAGMA user_version = {expected_ver};"))
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to stamp SQLite user_version: {err}"),
            )
        })
}
