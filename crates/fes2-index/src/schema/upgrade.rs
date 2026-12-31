//! Schema version checks, and in-place upgrades for index and lease databases written by older
//! versions of FeS2.
//!
//! A database written by a newer version is refused with an error, not downgraded.

use fes2_model::{ErrorCode, FesError, INDEX_SCHEMA_VERSION, INDEX_SCHEMA_VERSION_BASE};
use fes2_protocols::parse_temporal_bounds;
use rusqlite::{params, Connection};

pub(crate) fn read_user_version(conn: &Connection) -> Result<i64, FesError> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed reading SQLite user_version: {err}"),
            )
        })
}

pub(crate) fn has_rtree_conn(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT sqlite_compileoption_used('ENABLE_RTREE')",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v != 0)
    .unwrap_or(false)
}

pub(crate) fn expected_index_schema_version(has_rtree: bool) -> i64 {
    if has_rtree {
        INDEX_SCHEMA_VERSION
    } else {
        INDEX_SCHEMA_VERSION_BASE
    }
}

pub(crate) fn check_readable_index_schema_version(conn: &Connection) -> Result<(), FesError> {
    let expected = expected_index_schema_version(has_rtree_conn(conn));
    let current = read_user_version(conn)?;
    if current > expected {
        return Err(future_index_schema_error(current, expected));
    }
    if current < expected {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "SQLite index cache is at schema version v{current}; expected v{expected} (uninitialized or outdated)"
            ),
        )
        .with_suggestion("Run 'fes sync' to initialize or upgrade the SQLite index cache."));
    }
    Ok(())
}

pub(crate) fn check_readable_lease_schema_version(conn: &Connection) -> Result<(), FesError> {
    let current = read_user_version(conn)?;
    if current > fes2_model::LEASE_SCHEMA_VERSION {
        return Err(future_lease_schema_error(
            current,
            fes2_model::LEASE_SCHEMA_VERSION,
        ));
    }
    Ok(())
}

pub(crate) const LEASE_TABLE_DDL: &str = "
CREATE TABLE IF NOT EXISTS idx_lease (
    kb_root_key TEXT NOT NULL,
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    worker_id TEXT NOT NULL,
    run_id TEXT,
    claimed_at TEXT NOT NULL,
    heartbeat_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    PRIMARY KEY (kb_root_key, id)
);";

pub(crate) const FTS_TABLE_DDL: &str = "
CREATE VIRTUAL TABLE IF NOT EXISTS idx_fts USING fts5(
    kb UNINDEXED,
    id,
    title,
    summary,
    tags_text,
    body_text,
    aliases_text,
    identifiers_text,
    tokenize = 'porter unicode61'
);";

pub(crate) fn future_index_schema_error(found: i64, expected: i64) -> FesError {
    FesError::new(
        ErrorCode::SchemaMismatch,
        format!(
            "unsupported future SQLite index schema version v{found}; this fes2 {} binary supports up to v{expected}",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .with_suggestion(
        "Upgrade fes2 to match the SQLite cache schema version, or delete the derived SQLite cache file (or point FES2_CACHE_DIR to a fresh directory) and run 'fes sync' to rebuild it from Markdown.",
    )
}

fn current_exe_display() -> String {
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "<unknown>".to_owned())
}

pub(crate) fn future_lease_schema_error(found: i64, expected: i64) -> FesError {
    let exe = current_exe_display();
    FesError::new(
        ErrorCode::SchemaMismatch,
        format!(
            "unsupported future SQLite lease DB schema version v{found}; this fes2 {} binary ({exe}) supports up to lease_schema=v{expected}",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .with_suggestion(format!(
        "Running binary: {exe} (lease_schema=v{expected}). Check for dual fes binaries on PATH (`which -a fes`). Upgrade fes2 to match lease_schema=v{found}, or stop active workers and remove leases.db in the cache directory."
    ))
}

pub(crate) fn apply_legacy_schema_upgrades(conn: &Connection) -> Result<(), FesError> {
    ensure_lease_schema_upgraded(conn)?;
    ensure_edge_schema_upgraded(conn)?;
    ensure_file_stat_racy_hash_upgraded(conn)?;
    ensure_entry_mtime_upgraded(conn)?;
    ensure_entry_date_bounds_upgraded(conn)?;
    ensure_fts_schema_upgraded(conn)?;
    ensure_vec_chunk_schema_upgraded(conn)?;
    ensure_durable_claim_schema_upgraded(conn)?;
    reread_entries_without_a_text_id(conn)?;
    Ok(())
}

/// Before version 308, an entry whose `id:` is a number or a boolean was indexed under the id of
/// its path. Makes the next sync read again each file whose indexed entry has no text `id`, and
/// each file with no entry of its own because another held its id.
fn reread_entries_without_a_text_id(conn: &Connection) -> Result<(), FesError> {
    if read_user_version(conn)? >= 308 {
        return Ok(());
    }
    conn.execute_batch(
        "UPDATE idx_file_stat SET mtime_ns = -1, racy_hash = ''
         WHERE kind = 'md' AND NOT EXISTS (
             SELECT 1 FROM idx_entry e
             WHERE e.kb = idx_file_stat.kb AND e.id = idx_file_stat.entry_id
               AND e.rel_path = idx_file_stat.rel_path
               AND json_type(e.fields_json, '$.id') = 'text'
         );",
    )
    .map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed marking entries with a numeric id to be read again: {err}"),
        )
    })
}

fn ensure_fts_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_fts")?;
    if !cols.iter().any(|c| c == "aliases_text") || !cols.iter().any(|c| c == "identifiers_text") {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS idx_fts;
             {FTS_TABLE_DDL}
             DELETE FROM idx_kb_state;
             DELETE FROM idx_file_stat;"
        ))
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_fts table: {err}"),
            )
        })?;
    }
    Ok(())
}

fn table_column_names(conn: &Connection, table: &str) -> Result<Vec<String>, FesError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
        .filter_map(Result::ok)
        .collect();
    Ok(cols)
}

pub(crate) fn ensure_lease_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_lease")?;
    if !cols.iter().any(|c| c == "run_id") || !cols.iter().any(|c| c == "kb_root_key") {
        conn.execute_batch(&format!(
            "DROP TABLE IF EXISTS idx_lease; {LEASE_TABLE_DDL}"
        ))
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_lease table: {err}"),
            )
        })?;
    }
    conn.execute_batch("CREATE INDEX IF NOT EXISTS idx_lease_kb_root ON idx_lease (kb_root_key);")
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed creating idx_lease_kb_root index: {err}"),
            )
        })?;
    Ok(())
}

fn ensure_edge_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let has_legacy: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'idx_link'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if has_legacy {
        conn.execute_batch(
            "DROP TABLE IF EXISTS idx_link;
             DELETE FROM idx_kb_state;
             DELETE FROM idx_file_stat;",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading legacy idx_link table to idx_edge: {err}"),
            )
        })?;
    }
    Ok(())
}

fn ensure_file_stat_racy_hash_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_file_stat")?;
    if !cols.iter().any(|c| c == "racy_hash") {
        conn.execute_batch(
            "ALTER TABLE idx_file_stat ADD COLUMN racy_hash TEXT NOT NULL DEFAULT '';",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_file_stat.racy_hash column: {err}"),
            )
        })?;
    }
    Ok(())
}

fn ensure_entry_mtime_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_entry")?;
    if !cols.iter().any(|c| c == "mtime_ns") {
        conn.execute_batch(
            "ALTER TABLE idx_entry ADD COLUMN mtime_ns INTEGER NOT NULL DEFAULT 0;
             UPDATE idx_entry SET mtime_ns = COALESCE(
                 (SELECT fs.mtime_ns FROM idx_file_stat fs
                  WHERE fs.kb = idx_entry.kb AND fs.entry_id = idx_entry.id AND fs.kind = 'md'
                  LIMIT 1),
                 0
             );",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_entry.mtime_ns column: {err}"),
            )
        })?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_entry_mtime ON idx_entry (kb, mtime_ns DESC);",
    )
    .map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed creating idx_entry_mtime index: {err}"),
        )
    })?;
    Ok(())
}

fn ensure_entry_date_bounds_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_entry")?;
    let mut added = false;
    if !cols.iter().any(|c| c == "date_start_s") {
        conn.execute_batch("ALTER TABLE idx_entry ADD COLUMN date_start_s INTEGER;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed upgrading idx_entry.date_start_s: {err}"),
                )
            })?;
        added = true;
    }
    if !cols.iter().any(|c| c == "date_end_excl_s") {
        conn.execute_batch("ALTER TABLE idx_entry ADD COLUMN date_end_excl_s INTEGER;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed upgrading idx_entry.date_end_excl_s: {err}"),
                )
            })?;
        added = true;
    }
    if added {
        backfill_entry_date_bounds(conn)?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_entry_date_range ON idx_entry (kb, date_start_s, date_end_excl_s);",
    )
    .map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed creating idx_entry_date_range index: {err}"),
        )
    })?;
    Ok(())
}

fn backfill_entry_date_bounds(conn: &Connection) -> Result<(), FesError> {
    let rows: Vec<(String, String, String)> = {
        let mut stmt = conn
            .prepare(
                "SELECT kb, id, val_text FROM idx_field_scalar \
                 WHERE field = 'date' AND TRIM(val_text) != ''",
            )
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        let iter = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        let mut out = Vec::new();
        for row in iter {
            out.push(row.map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?);
        }
        out
    };
    let mut upd = conn
        .prepare(
            "UPDATE idx_entry SET date_start_s = ?1, date_end_excl_s = ?2 \
             WHERE kb = ?3 AND id = ?4 AND date_start_s IS NULL",
        )
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    for (kb, id, raw) in rows {
        if let Some((start_s, end_excl_s, _)) = parse_temporal_bounds(raw.trim()) {
            upd.execute(params![start_s, end_excl_s, kb, id])
                .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
        }
    }
    Ok(())
}

fn ensure_vec_chunk_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let cols = table_column_names(conn, "idx_vec_chunk")?;
    let required = [
        "kb",
        "id",
        "content_hash",
        "chunk_idx",
        "model_id",
        "dim",
        "char_start",
        "char_end",
        "vec_blob",
    ];
    let has_all = required.iter().all(|c| cols.iter().any(|col| col == c));
    if !has_all {
        conn.execute_batch(
            "DROP TABLE IF EXISTS idx_vec_chunk;
             CREATE TABLE idx_vec_chunk (
                 kb TEXT NOT NULL,
                 id TEXT NOT NULL,
                 content_hash TEXT NOT NULL,
                 chunk_idx INTEGER NOT NULL,
                 model_id TEXT NOT NULL,
                 dim INTEGER NOT NULL,
                 char_start INTEGER NOT NULL,
                 char_end INTEGER NOT NULL,
                 vec_blob BLOB NOT NULL,
                 PRIMARY KEY (kb, id, content_hash, chunk_idx)
             );
             CREATE INDEX IF NOT EXISTS idx_vec_chunk_kb_model
                 ON idx_vec_chunk (kb, model_id, id, content_hash);",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_vec_chunk table: {err}"),
            )
        })?;
    }
    Ok(())
}

fn ensure_durable_claim_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let prev_ver = read_user_version(conn)?;
    let cols = table_column_names(conn, "idx_durable_claim")?;
    let required = [
        "kb",
        "id",
        "action",
        "worker_id",
        "run_id",
        "expires_at",
        "expires_at_ns",
        "claimed_ts_ns",
        "released_at_ns",
        "post_claim_transitions",
    ];
    let has_all = required.iter().all(|c| cols.iter().any(|col| col == c));
    if !has_all {
        conn.execute_batch(
            "DROP TABLE IF EXISTS idx_durable_claim;
             CREATE TABLE idx_durable_claim (
                 kb TEXT NOT NULL,
                 id TEXT NOT NULL,
                 action TEXT NOT NULL,
                 worker_id TEXT,
                 run_id TEXT,
                 expires_at TEXT,
                 expires_at_ns INTEGER,
                 claimed_ts_ns INTEGER,
                 released_at_ns INTEGER,
                 post_claim_transitions TEXT,
                 PRIMARY KEY (kb, id)
             );
             CREATE INDEX IF NOT EXISTS idx_durable_claim_kb
                 ON idx_durable_claim (kb, action, expires_at_ns);",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed upgrading idx_durable_claim table: {err}"),
            )
        })?;
    }
    if !has_all || (prev_ver > 0 && prev_ver < 302) {
        crate::durable_claim_store::backfill_durable_claims_from_meta_records(conn)?;
    }
    Ok(())
}

pub(crate) fn ensure_location_rtree_upgraded(conn: &Connection) -> Result<(), FesError> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS idx_location_rtree USING rtree(
            loc_rowid, min_lat, max_lat, min_lon, max_lon
        );
        INSERT INTO idx_location_rtree (loc_rowid, min_lat, max_lat, min_lon, max_lon)
        SELECT l.loc_rowid, l.min_lat, l.max_lat, l.min_lon, l.max_lon
        FROM idx_location l
        WHERE l.min_lat IS NOT NULL
          AND l.max_lat IS NOT NULL
          AND l.min_lon IS NOT NULL
          AND l.max_lon IS NOT NULL
          AND l.min_lat <= l.max_lat
          AND l.min_lon <= l.max_lon
          AND NOT EXISTS (
              SELECT 1 FROM idx_location_rtree r WHERE r.loc_rowid = l.loc_rowid
          );",
    )
    .map_err(|err| {
        FesError::new(
            ErrorCode::IndexError,
            format!("failed to initialize or backfill idx_location_rtree: {err}"),
        )
    })
}

#[cfg(test)]
mod tests {
    use crate::schema::sql::SqliteIndex;
    use fes2_model::ErrorCode;
    use rusqlite::Connection;
    use tempfile::TempDir;

    #[test]
    fn future_sqlite_index_and_lease_versions_emit_actionable_diagnostics() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("future.db");
        {
            let _idx = SqliteIndex::open(&db_path).unwrap();
        }
        {
            let raw = Connection::open(&db_path).unwrap();
            raw.execute_batch("PRAGMA user_version = 999;").unwrap();
        }
        let err_rw = SqliteIndex::open(&db_path).err().unwrap();
        assert_eq!(err_rw.code, ErrorCode::SchemaMismatch);
        assert!(err_rw.message.contains("v999"));
        assert!(err_rw.suggestion().unwrap_or("").contains("Upgrade fes2"));

        let err_ro = SqliteIndex::open_read_only(&db_path).err().unwrap();
        assert_eq!(err_ro.code, ErrorCode::SchemaMismatch);
        assert!(err_ro.message.contains("v999"));

        let lease_dir = tmp.path().join("lease-case");
        std::fs::create_dir_all(&lease_dir).unwrap();
        let lease_db = lease_dir.join("leases.db");
        {
            let raw = Connection::open(&lease_db).unwrap();
            raw.execute_batch("PRAGMA user_version = 99;").unwrap();
        }
        let err_lease = SqliteIndex::open(&lease_dir.join("idx.db")).err().unwrap();
        assert_eq!(err_lease.code, ErrorCode::SchemaMismatch);
        assert!(err_lease.message.contains("v99"));
        assert!(err_lease.message.contains("lease_schema=v"));
        assert!(err_lease.suggestion().unwrap_or("").contains("leases.db"));
        assert!(err_lease
            .suggestion()
            .unwrap_or("")
            .contains("which -a fes"));
        if let Ok(exe) = std::env::current_exe() {
            let exe_str = exe.display().to_string();
            assert!(err_lease.message.contains(&exe_str));
            assert!(err_lease.suggestion().unwrap_or("").contains(&exe_str));
        }
    }

    #[test]
    fn lease_db_v1_upgrade_drops_legacy_rows_and_stamps_v2() {
        let tmp = tempfile::tempdir().unwrap();
        let lease_db = tmp.path().join("leases.db");
        {
            let raw = Connection::open(&lease_db).unwrap();
            raw.execute_batch(super::LEASE_TABLE_DDL).unwrap();
            raw.execute(
                "INSERT INTO idx_lease (kb_root_key, kb, id, worker_id, run_id, claimed_at, heartbeat_at, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
                rusqlite::params!["/old/canonical/kb", "sw", "task-1", "w-old", "r-old"],
            )
            .unwrap();
            raw.execute_batch("PRAGMA user_version = 1;").unwrap();
        }
        let _idx = SqliteIndex::open(&tmp.path().join("idx.db")).unwrap();
        let raw = Connection::open(&lease_db).unwrap();
        let ver: i64 = raw
            .query_row("PRAGMA user_version;", [], |r| r.get(0))
            .unwrap();
        let count: i64 = raw
            .query_row("SELECT COUNT(*) FROM idx_lease;", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, fes2_model::LEASE_SCHEMA_VERSION);
        assert_eq!(
            count, 0,
            "legacy v1 lease rows must be cleared on v2 upgrade"
        );
    }
}
