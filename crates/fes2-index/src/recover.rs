//! Moves a damaged index database out of the way, so that the next open builds a new one.
//!
//! SQLite itself judges the damage (`PRAGMA integrity_check`), and only after an index error: a
//! busy database, one that cannot be read for now, or a damaged `leases.db`, never moves the index.
//! A failing disk (`EIO`) counts as damage, as it does for SQLite. The damaged file is kept, under a
//! name `fes cache gc` does not touch.

use crate::SqliteIndex;
use chrono::Utc;
use fes2_model::{ErrorCode, FesError};
use rusqlite::{ffi, Connection, OpenFlags};
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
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
/// The message of an error is a full sentence for the user.
pub fn set_aside_damaged_index(db_path: &Path) -> Result<Option<MovedIndex>, FesError> {
    // First without the lock: checking a large, sound index takes seconds, and every open in the
    // cache directory would wait for it.
    if inspect_damage(db_path, lock_for_open(db_path)).is_none() {
        return Ok(None);
    }
    let lock_path = swap_lock_path(db_path);
    let _lock = open_lock_file(&lock_path)
        .and_then(|file| file.lock().map(|()| file))
        .map_err(|err| {
            io_error(
                "Could not check the index database for damage: failed locking",
                &lock_path,
                &err,
            )
        })?;
    let Some(damaged) = inspect_damage(db_path, None) else {
        return Ok(None);
    };
    let had_change_log = has_rows(&damaged, "idx_change");
    let had_embeddings = has_rows(&damaged, "idx_vec_chunk");
    // A process that closes the database last deletes `-wal` by name, which after the move is the
    // new database's. This connection, open until then, keeps every other from being the last.
    let kept_open = if cfg!(windows) {
        drop(damaged);
        None
    } else {
        Some(damaged)
    };
    let moved_to = move_aside(db_path)?;
    drop(kept_open);
    Ok(Some(MovedIndex {
        moved_to,
        had_change_log,
        had_embeddings,
    }))
}

/// Held while a database is opened and first read, so that none is moved between the two: SQLite
/// finds `-wal` and `-shm` by name, and the old database would share the new one's. `None` where
/// the lock cannot be had, such as in a read-only directory; the open goes ahead without it.
pub(crate) fn lock_for_open(db_path: &Path) -> Option<File> {
    let file = open_lock_file(&swap_lock_path(db_path)).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

/// One lock for every index in the cache directory, so that `fes cache gc` has none to clean up.
fn swap_lock_path(db_path: &Path) -> PathBuf {
    db_path.with_file_name("index-swap.lock")
}

fn open_lock_file(path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)
}

/// A connection to the database if it is damaged. `None` when it is sound, or when something
/// other than damage stops the check.
///
/// `open_lock` is let go after the first read, before the long check.
fn inspect_damage(db_path: &Path, open_lock: Option<File>) -> Option<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db_path, flags).ok()?;
    let _ = conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    drop(open_lock);
    let verdict = conn
        .busy_timeout(Duration::from_secs(10))
        .and_then(|()| conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get::<_, String>(0)));
    let damaged = match verdict {
        Ok(text) => reports_damage(&text, |page| disk_fails_at(&conn, db_path, page)),
        Err(err) => is_damage(&err),
    };
    damaged.then_some(conn)
}

/// Reads the first problem that the check found. A page it could not read, as when a network disk
/// drops out, is a problem to SQLite but says nothing about the file, unless the disk itself fails.
/// `disk_fails` answers that for a free or overflow page, where SQLite does not say why.
fn reports_damage(text: &str, disk_fails: impl Fn(u64) -> bool) -> bool {
    if text == "ok" {
        return false;
    }
    if let Some((_, page)) = text.split_once("failed to get page ") {
        return page.trim().parse().is_ok_and(disk_fails);
    }
    match text.split_once("unable to get the page. error code=") {
        Some((_, code)) => code.trim().parse().is_ok_and(|code: i32| {
            matches!(code & 0xff, ffi::SQLITE_CORRUPT | ffi::SQLITE_NOTADB)
                || code == ffi::SQLITE_IOERR_CORRUPTFS
        }),
        None => true,
    }
}

/// Reads a page again to learn why it cannot be read. True for the errors of a failing disk, which
/// SQLite counts as corruption on Unix (`SQLITE_IOERR_CORRUPTFS`) and never on Windows.
#[cfg(unix)]
fn disk_fails_at(conn: &Connection, db_path: &Path, page: u64) -> bool {
    use std::os::unix::fs::FileExt;
    use std::sync::{Mutex, PoisonError};
    /// `EIO`, `ENXIO`, `ERANGE` and, on macOS only, `EDEVERR`: the list in SQLite's `unixRead`.
    const DISK_FAILS: &[i32] = if cfg!(target_os = "macos") {
        &[5, 6, 34, 83]
    } else {
        &[5, 6, 34]
    };
    /// Closing any handle of a file drops every POSIX lock this process has on it, also those of
    /// SQLite's open connections. So these stay open, one for each index file.
    static KEPT_OPEN: Mutex<Vec<(IndexFileId, File)>> = Mutex::new(Vec::new());

    let Ok(size) = conn.query_row("PRAGMA page_size", [], |r| r.get::<_, u32>(0)) else {
        return false;
    };
    let Some(id) = index_file_id(db_path) else {
        return false;
    };
    let mut kept = KEPT_OPEN.lock().unwrap_or_else(PoisonError::into_inner);
    if !kept.iter().any(|(known, _)| *known == id) {
        let Ok(file) = File::open(db_path) else {
            return false;
        };
        kept.push((id, file));
    }
    let offset = page.saturating_sub(1).saturating_mul(u64::from(size));
    kept.iter()
        .find(|(known, _)| *known == id)
        .and_then(|(_, file)| file.read_at(&mut vec![0; size as usize], offset).err())
        .and_then(|err| err.raw_os_error())
        .is_some_and(|code| DISK_FAILS.contains(&code))
}

#[cfg(not(unix))]
fn disk_fails_at(_: &Connection, _: &Path, _: u64) -> bool {
    false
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

/// Companions go first, so that a move cut short leaves the damaged database in place for the next
/// command to find.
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
            // The last process to close a database deletes its companions.
            if from != db_path && err.kind() == ErrorKind::NotFound {
                continue;
            }
            for (from, to) in moved.iter().rev() {
                let _ = std::fs::rename(to, from);
            }
            return Err(io_error(
                "The index database is damaged, and FeS2 could not move it aside. Stop other processes that use it, such as `fes serve` or `fes mcp`, and run the command again. Failed moving",
                &from,
                &err,
            ));
        }
        moved.push((from, to));
    }
    Ok(target)
}

fn rename_patiently(from: &Path, to: &Path) -> std::io::Result<()> {
    let attempts = if cfg!(windows) { MOVE_ATTEMPTS } else { 1 };
    for _ in 1..attempts {
        match std::fs::rename(from, to) {
            Err(err) if err.kind() != ErrorKind::NotFound => {}
            done => return done,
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

#[cfg(test)]
mod tests {
    use super::{reports_damage, set_aside_damaged_index};
    use crate::SqliteIndex;

    #[test]
    fn a_page_that_cannot_be_read_is_damage_only_if_the_disk_fails() {
        let judge = |problem: &str, disk_fails: bool| {
            let text = format!("*** in database main ***\n{problem}");
            reports_damage(&text, |page| page == 227 && disk_fails)
        };
        for (code, damaged) in [
            (266, false),
            (3082, false),
            (7, false),
            (11, true),
            (26, true),
            (8458, true),
        ] {
            let problem = format!("Tree 6 page 227: unable to get the page. error code={code}");
            assert_eq!(judge(&problem, false), damaged, "{code}");
        }
        assert!(!judge("Freelist: failed to get page 227", false));
        assert!(judge("Freelist: failed to get page 227", true));
        assert!(judge(
            "Tree 6 page 227: btreeInitPage() returns error code 11",
            false
        ));
        assert!(!reports_damage("ok", |_| true));
    }

    #[test]
    fn a_sound_index_stays_and_a_damaged_one_moves_only_under_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("i.db");
        let index = SqliteIndex::open(&db).unwrap();
        assert_eq!(set_aside_damaged_index(&db).unwrap(), None);
        drop(index);

        // Without the lock a sound index is still just sound, and a damaged one stays in place.
        std::fs::remove_file(dir.path().join("index-swap.lock")).unwrap();
        std::fs::create_dir(dir.path().join("index-swap.lock")).unwrap();
        assert_eq!(set_aside_damaged_index(&db).unwrap(), None);
        std::fs::write(&db, b"junk".repeat(500)).unwrap();
        let err = set_aside_damaged_index(&db).unwrap_err();
        assert!(err.message.contains("index-swap.lock"), "{err}");
        assert!(db.is_file());
    }
}
