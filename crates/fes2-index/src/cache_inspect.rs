//! Lists the KB root paths recorded in a SQLite file, when the file is a FeS2 index database.
//!
//! The file is opened read-only. One with no `idx_kb_state` table, such as `leases.db`, is
//! reported as not an index.

use crate::recover::lock_for_open;
use rusqlite::{Connection, OpenFlags};
use std::path::{Path, PathBuf};

/// Inspects a SQLite file in read-only mode and returns the recorded KB root paths from
/// `idx_kb_state`, or `None` when the file is not a FeS2 per-KB index database (for example
/// `leases.db` or an unrelated database).
///
/// A file that cannot be read is also `None`: `fes cache gc` deletes only what it can identify.
pub fn inspect_cache_db_kb_roots(db_path: &Path) -> Option<Vec<PathBuf>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let _no_swap = lock_for_open(db_path);
    let conn = Connection::open_with_flags(db_path, flags).ok()?;
    let has_table: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'idx_kb_state' LIMIT 1",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if !has_table {
        return None;
    }
    let mut stmt = conn
        .prepare("SELECT root_path FROM idx_kb_state ORDER BY kb ASC")
        .ok()?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0)).ok()?;
    let mut roots = Vec::new();
    for row in rows {
        let Ok(raw) = row else {
            return None;
        };
        if !raw.trim().is_empty() {
            roots.push(PathBuf::from(raw));
        }
    }
    Some(roots)
}
