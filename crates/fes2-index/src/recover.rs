//! Moves a damaged index database out of the way, so that the next open builds a new one.
//!
//! SQLite itself judges the damage (`PRAGMA integrity_check`), and only after an index error: a
//! busy or unreadable database, or a damaged `leases.db`, never moves the index. The damaged file
//! is kept, under a name `fes cache gc` does not touch.

use crate::SqliteIndex;
use chrono::Utc;
use fes2_model::{ErrorCode, FesError};
use rusqlite::{Connection, OpenFlags};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Files SQLite keeps beside a database. They belong to it and move with it.
const COMPANION_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];
/// Windows refuses to move a file another process has open; a short command soon closes it.
const MOVE_ATTEMPTS: u32 = 40;
const MOVE_RETRY: Duration = Duration::from_millis(50);

/// Which file on disk a path named, to notice that another one has taken its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexFileId {
    dev: u64,
    ino: u64,
}

/// The identity of the file at `path`. `None` when there is none, and always on Windows, where
/// an index that is open cannot be moved.
pub fn index_file_id(path: &Path) -> Option<IndexFileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(IndexFileId {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// A damaged index that was moved. The two flags say whether it held data that a sync does not
/// rebuild; `None` when the damage hides the answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovedIndex {
    pub moved_to: PathBuf,
    pub had_change_log: Option<bool>,
    pub had_embeddings: Option<bool>,
}

impl SqliteIndex {
    /// The file this handle opened.
    pub fn file_id(&self) -> Option<IndexFileId> {
        self.file_id
    }

    /// True when `db_path` no longer names the file this handle has open, because another process
    /// moved a damaged index and built a new one, or someone deleted it.
    pub fn is_replaced(&self, db_path: &Path) -> bool {
        self.file_id != index_file_id(db_path)
    }
}

/// Moves the index at `db_path` aside if it is damaged. Returns `None`, and changes nothing, if
/// it is not: also when another process has just replaced it, since the check runs under a lock.
pub fn set_aside_damaged_index(db_path: &Path) -> Result<Option<MovedIndex>, FesError> {
    let lock_path = with_suffix(db_path, ".recover.lock");
    let lock = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|err| io_error("failed opening lock file", &lock_path, &err))?;
    lock.lock()
        .map_err(|err| io_error("failed locking", &lock_path, &err))?;
    let result = match inspect_damage(db_path) {
        Some((had_change_log, had_embeddings)) => move_aside(db_path).map(|moved_to| {
            Some(MovedIndex {
                moved_to,
                had_change_log,
                had_embeddings,
            })
        }),
        None => Ok(None),
    };
    let _ = lock.unlock();
    result
}

/// `None` when the database is sound, or when something other than damage stops the check.
fn inspect_damage(db_path: &Path) -> Option<(Option<bool>, Option<bool>)> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).ok()?;
    let verdict = conn
        .busy_timeout(Duration::from_secs(10))
        .and_then(|()| conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0)));
    let damaged = match verdict {
        Ok(text) => text != "ok",
        Err(err) => is_damage(&err),
    };
    damaged.then(|| {
        (
            has_rows(&conn, "idx_change"),
            has_rows(&conn, "idx_vec_chunk"),
        )
    })
}

fn is_damage(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
    )
}

fn has_rows(conn: &Connection, table: &str) -> Option<bool> {
    conn.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table})"), [], |r| {
        r.get(0)
    })
    .ok()
}

/// Companions go first: a process that opened the path between the two steps would otherwise have
/// the log of its new database taken away.
fn move_aside(db_path: &Path) -> Result<PathBuf, FesError> {
    let stamp = Utc::now().format("%Y%m%dT%H%M%S%3fZ");
    let mut target = with_suffix(db_path, &format!(".damaged-{stamp}"));
    let mut n = 1;
    while target.symlink_metadata().is_ok() {
        n += 1;
        target = with_suffix(db_path, &format!(".damaged-{stamp}-{n}"));
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    let files = COMPANION_SUFFIXES
        .iter()
        .map(|s| (with_suffix(db_path, s), with_suffix(&target, s)))
        .filter(|(from, _)| from.symlink_metadata().is_ok())
        .chain([(db_path.to_path_buf(), target.clone())]);
    for (from, to) in files {
        if let Err(err) = rename_patiently(&from, &to) {
            for (from, to) in moved.iter().rev() {
                let _ = std::fs::rename(to, from);
            }
            return Err(io_error("failed moving aside", &from, &err));
        }
        moved.push((from, to));
    }
    Ok(target)
}

fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    let attempts = if cfg!(windows) { MOVE_ATTEMPTS } else { 1 };
    for _ in 1..attempts {
        if std::fs::rename(from, to).is_ok() {
            return Ok(());
        }
        std::thread::sleep(MOVE_RETRY);
    }
    std::fs::rename(from, to)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_owned();
    raw.push(suffix);
    PathBuf::from(raw)
}

fn io_error(what: &str, path: &Path, err: &std::io::Error) -> FesError {
    FesError::new(
        ErrorCode::IoError,
        format!("{what} '{}': {err}", path.display()),
    )
}
