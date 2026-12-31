//! A bounded pool of read-only index connections, so that reads on several threads run in parallel
//! and do not wait for the writer.

use crate::recover::{index_file_id, lock_for_open, IndexFileId};
use crate::schema::sql::{LeaseStore, SqliteIndex};
use fes2_model::{ErrorCode, FesError};
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const DEFAULT_MAX_IDLE_READERS: usize = 16;

const READ_ONLY_PRAGMAS: &str = "PRAGMA busy_timeout = 5000; PRAGMA query_only = ON;";

fn open_read_only_conn(path: &Path, label: &str) -> Result<Connection, FesError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!(
                "failed to open read-only SQLite {label} '{}': {err}",
                path.display()
            ),
        )
    })?;
    conn.execute_batch(READ_ONLY_PRAGMAS).map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed to set read-only pragmas on SQLite {label}: {err}"),
        )
    })?;
    Ok(conn)
}

fn try_open_read_only_lease_store(db_path: &Path) -> Result<LeaseStore, FesError> {
    let Some(parent) = db_path.parent() else {
        return Ok(LeaseStore::Disabled);
    };
    let lease_path = parent.join("leases.db");
    if lease_path.is_file() {
        let conn = open_read_only_conn(&lease_path, "lease DB")?;
        match crate::schema::upgrade::check_readable_lease_schema_version(&conn) {
            Ok(()) => Ok(LeaseStore::External(conn)),
            Err(err) if err.code == ErrorCode::SchemaMismatch => Ok(LeaseStore::Unavailable(err)),
            Err(err) => Err(err),
        }
    } else {
        Ok(LeaseStore::Disabled)
    }
}

impl SqliteIndex {
    /// Opens a read-only SQLite WAL reader connection (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`)
    /// with `PRAGMA busy_timeout = 5000` and `PRAGMA query_only = ON`.
    pub fn open_read_only(db_path: &Path) -> Result<Self, FesError> {
        let _no_swap = lock_for_open(db_path);
        let file_id = index_file_id(db_path);
        let conn = open_read_only_conn(db_path, "index")?;
        crate::schema::upgrade::check_readable_index_schema_version(&conn)?;
        let lease_store = try_open_read_only_lease_store(db_path)?;
        let mut index = Self::from_read_only_conns(conn, lease_store);
        index.file_id = file_id;
        Ok(index)
    }

    /// Lazily opens `leases.db` read-only if this read-only handle was created before `leases.db`
    /// existed on disk and the file is now present.
    pub(crate) fn ensure_read_only_lease_conn(&mut self, db_path: &Path) -> Result<(), FesError> {
        if self.read_only && matches!(self.lease_store, LeaseStore::Disabled) {
            self.lease_store = try_open_read_only_lease_store(db_path)?;
        }
        Ok(())
    }
}

/// Thread-safe (`Send + Sync`) bounded pool of read-only SQLite WAL connections.
///
/// Connections are checked out without blocking on the serialized write coordinator and returned
/// to a bounded idle pool on drop so concurrent readers execute in parallel across threads.
pub struct SqliteReadPool {
    db_path: PathBuf,
    max_idle: usize,
    idle: Mutex<Vec<SqliteIndex>>,
    /// The index file known to be synced (see [`SqliteReadPool::follow_replaced_file`]).
    synced_file: Mutex<Option<IndexFileId>>,
}

/// RAII lease of a read-only [`SqliteIndex`] checked out from [`SqliteReadPool`].
pub struct PooledReadIndex<'a> {
    pool: &'a SqliteReadPool,
    index: Option<SqliteIndex>,
}

impl PooledReadIndex<'_> {
    /// Borrows the checked-out read-only index connection.
    pub fn as_index(&self) -> Result<&SqliteIndex, FesError> {
        self.index.as_ref().ok_or_else(|| {
            FesError::new(
                ErrorCode::IndexError,
                "pooled SQLite read connection is unavailable",
            )
        })
    }
}

impl Drop for PooledReadIndex<'_> {
    fn drop(&mut self) {
        if let Some(index) = self.index.take() {
            self.pool.return_reader(index);
        }
    }
}

impl SqliteReadPool {
    /// Opens a read-only WAL connection pool with [`DEFAULT_MAX_IDLE_READERS`] idle capacity,
    /// eagerly validating that `db_path` can be opened read-only and warming one connection.
    pub fn open(db_path: impl Into<PathBuf>) -> Result<Self, FesError> {
        Self::with_max_idle(db_path, DEFAULT_MAX_IDLE_READERS)
    }

    /// Opens a read-only WAL connection pool with custom bounded idle connection capacity.
    pub fn with_max_idle(db_path: impl Into<PathBuf>, max_idle: usize) -> Result<Self, FesError> {
        let db_path = db_path.into();
        let cap = max_idle.max(1);
        let initial = SqliteIndex::open_read_only(&db_path)?;
        let synced_file = Mutex::new(initial.file_id());
        let mut idle = Vec::with_capacity(cap.min(8));
        idle.push(initial);
        Ok(Self {
            db_path,
            max_idle: cap,
            idle: Mutex::new(idle),
            synced_file,
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn max_idle(&self) -> usize {
        self.max_idle
    }

    pub fn idle_count(&self) -> usize {
        self.idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// Runs `sync` if the index file is not the one this pool last read, because a damaged index
    /// was moved aside or the file was deleted. Until then the new file may lack entries, so
    /// other readers wait.
    pub fn follow_replaced_file(
        &self,
        sync: impl FnOnce() -> Result<(), FesError>,
    ) -> Result<(), FesError> {
        let mut synced = self
            .synced_file
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *synced != index_file_id(&self.db_path) {
            sync()?;
            *synced = index_file_id(&self.db_path);
        }
        Ok(())
    }

    /// Acquires a read-only connection from the pool, opening a new one on demand if all idle
    /// connections are currently checked out.
    pub fn acquire(&self) -> Result<PooledReadIndex<'_>, FesError> {
        let index = self.take_or_open_reader()?;
        Ok(PooledReadIndex {
            pool: self,
            index: Some(index),
        })
    }

    /// Executes `f` against a pooled read-only [`SqliteIndex`] and returns the connection on exit.
    pub fn with_reader<T, F>(&self, f: F) -> Result<T, FesError>
    where
        F: FnOnce(&SqliteIndex) -> Result<T, FesError>,
    {
        let guard = self.acquire()?;
        let index = guard.as_index()?;
        f(index)
    }

    fn take_or_open_reader(&self) -> Result<SqliteIndex, FesError> {
        let cached = {
            let mut guard = self
                .idle
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard.retain(|index| !index.is_replaced(&self.db_path));
            guard.pop()
        };
        match cached {
            Some(mut index) => {
                index.ensure_read_only_lease_conn(&self.db_path)?;
                Ok(index)
            }
            None => SqliteIndex::open_read_only(&self.db_path),
        }
    }

    fn return_reader(&self, index: SqliteIndex) {
        let mut guard = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.len() < self.max_idle {
            guard.push(index);
        }
    }
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<SqliteReadPool>();
};
