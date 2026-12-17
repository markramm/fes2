use fes2_model::{ErrorCode, FesError};
use rusqlite::Connection;
use std::path::Path;

pub struct SqliteIndex {
    pub(crate) conn: Connection,
    write_tx_count: usize,
}

const LEASE_TABLE_DDL: &str = "
CREATE TABLE IF NOT EXISTS idx_lease (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    worker_id TEXT NOT NULL,
    run_id TEXT,
    claimed_at TEXT NOT NULL,
    heartbeat_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    PRIMARY KEY (kb, id)
);";

const SCHEMA_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS idx_kb_state (
    kb TEXT PRIMARY KEY,
    root_path TEXT NOT NULL,
    schema_hash TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS idx_file_stat (
    kb TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    kind TEXT NOT NULL,
    entry_id TEXT NOT NULL,
    mtime_ns INTEGER NOT NULL,
    size INTEGER NOT NULL,
    PRIMARY KEY (kb, rel_path)
);

CREATE TABLE IF NOT EXISTS idx_entry (
    entry_rowid INTEGER PRIMARY KEY,
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    title TEXT NOT NULL,
    entry_type TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    summary TEXT,
    content_hash TEXT NOT NULL,
    fm_start INTEGER NOT NULL,
    fm_end INTEGER NOT NULL,
    body_start INTEGER NOT NULL,
    body_end INTEGER NOT NULL,
    fields_json TEXT NOT NULL,
    mtime_ns INTEGER NOT NULL DEFAULT 0,
    date_start_s INTEGER,
    date_end_excl_s INTEGER,
    direct_status TEXT,
    verified_anchors INTEGER NOT NULL,
    stale_anchors INTEGER NOT NULL,
    negative_sweeps INTEGER NOT NULL,
    corroborating_sweeps INTEGER NOT NULL,
    open_challenges INTEGER NOT NULL,
    UNIQUE (kb, id)
);
CREATE INDEX IF NOT EXISTS idx_entry_kb_type ON idx_entry (kb, entry_type);

CREATE VIRTUAL TABLE IF NOT EXISTS idx_fts USING fts5(
    kb UNINDEXED,
    id,
    title,
    summary,
    tags_text,
    body_text,
    tokenize = 'porter unicode61'
);

CREATE TABLE IF NOT EXISTS idx_field_scalar (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    field TEXT NOT NULL,
    val_text TEXT NOT NULL,
    val_num REAL,
    PRIMARY KEY (kb, id, field)
);
CREATE INDEX IF NOT EXISTS idx_field_scalar_lookup ON idx_field_scalar (kb, field, val_text);
CREATE INDEX IF NOT EXISTS idx_field_scalar_field_val ON idx_field_scalar (field, val_text, kb);
CREATE INDEX IF NOT EXISTS idx_field_scalar_field_val_id ON idx_field_scalar (field, val_text, kb, id);

CREATE TABLE IF NOT EXISTS idx_field_list (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    field TEXT NOT NULL,
    item_text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_field_list_entry ON idx_field_list (kb, id);
CREATE INDEX IF NOT EXISTS idx_field_list_lookup ON idx_field_list (kb, field, item_text);
CREATE INDEX IF NOT EXISTS idx_field_list_field_item ON idx_field_list (field, item_text, kb);
CREATE INDEX IF NOT EXISTS idx_field_list_field_item_id ON idx_field_list (field, item_text, kb, id);

CREATE TABLE IF NOT EXISTS idx_edge (
    src_kb TEXT NOT NULL,
    src_id TEXT NOT NULL,
    relation TEXT NOT NULL,
    dst_kb TEXT NOT NULL,
    dst_id TEXT NOT NULL,
    via_kb TEXT,
    via_id TEXT,
    src_role TEXT,
    dst_role TEXT,
    weight REAL,
    epistemic_role TEXT,
    source_kind TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_edge_src ON idx_edge (src_kb, src_id, relation);
CREATE INDEX IF NOT EXISTS idx_edge_dst ON idx_edge (dst_kb, dst_id, relation);
CREATE INDEX IF NOT EXISTS idx_edge_rel ON idx_edge (relation, src_kb, dst_kb);
CREATE INDEX IF NOT EXISTS idx_edge_via ON idx_edge (via_kb, via_id);
CREATE INDEX IF NOT EXISTS idx_edge_epistemic ON idx_edge (epistemic_role, dst_kb, dst_id, src_kb, src_id);

CREATE TABLE IF NOT EXISTS idx_relation_meta (
    kb TEXT NOT NULL,
    relation TEXT NOT NULL,
    topology TEXT NOT NULL,
    parent TEXT,
    PRIMARY KEY (kb, relation)
);

CREATE TABLE IF NOT EXISTS idx_span (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    kind TEXT NOT NULL,
    selector TEXT NOT NULL,
    start_line INTEGER NOT NULL,
    end_line INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_span_entry ON idx_span (kb, id);

CREATE TABLE IF NOT EXISTS idx_lease (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    worker_id TEXT NOT NULL,
    run_id TEXT,
    claimed_at TEXT NOT NULL,
    heartbeat_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    PRIMARY KEY (kb, id)
);

CREATE TABLE IF NOT EXISTS idx_temporal (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    slot TEXT NOT NULL,
    start_s INTEGER NOT NULL,
    end_excl_s INTEGER NOT NULL,
    end_open INTEGER NOT NULL,
    precision TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_temporal_kb_id ON idx_temporal (kb, id);
CREATE INDEX IF NOT EXISTS idx_temporal_range ON idx_temporal (start_s, end_excl_s, kb, id);

CREATE TABLE IF NOT EXISTS idx_location (
    loc_rowid INTEGER PRIMARY KEY,
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    slot TEXT NOT NULL,
    precision TEXT NOT NULL,
    country TEXT,
    region TEXT,
    subregion TEXT,
    code TEXT,
    normalized_address TEXT,
    lat REAL,
    lon REAL,
    min_lat REAL,
    max_lat REAL,
    min_lon REAL,
    max_lon REAL
);
CREATE INDEX IF NOT EXISTS idx_location_kb_id ON idx_location (kb, id);
CREATE INDEX IF NOT EXISTS idx_location_addr ON idx_location (normalized_address, kb, id);
CREATE INDEX IF NOT EXISTS idx_location_jur ON idx_location (country, region, subregion, code);

CREATE TABLE IF NOT EXISTS idx_quantity (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    slot TEXT NOT NULL,
    value REAL NOT NULL,
    value_micros INTEGER NOT NULL,
    unit TEXT NOT NULL,
    kind TEXT NOT NULL,
    summable INTEGER NOT NULL,
    as_of TEXT,
    period TEXT,
    denominator TEXT
);
CREATE INDEX IF NOT EXISTS idx_quantity_kb_id ON idx_quantity (kb, id);
CREATE INDEX IF NOT EXISTS idx_quantity_uk ON idx_quantity (unit, kind, value_micros);

CREATE TABLE IF NOT EXISTS idx_identifier (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    scheme TEXT NOT NULL,
    value TEXT NOT NULL,
    normalized TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_identifier_kb_id ON idx_identifier (kb, id);
CREATE INDEX IF NOT EXISTS idx_identifier_norm ON idx_identifier (normalized, scheme, kb);

CREATE TABLE IF NOT EXISTS idx_alias (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    alias TEXT NOT NULL,
    normalized TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_alias_kb_id ON idx_alias (kb, id);
CREATE INDEX IF NOT EXISTS idx_alias_norm ON idx_alias (normalized, kb);

CREATE TABLE IF NOT EXISTS idx_hub_spoke (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    spoke_kb TEXT NOT NULL,
    spoke_id TEXT NOT NULL,
    role TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_hub_spoke_hub ON idx_hub_spoke (kb, id);
CREATE INDEX IF NOT EXISTS idx_hub_spoke_spoke ON idx_hub_spoke (spoke_kb, spoke_id);

CREATE TABLE IF NOT EXISTS idx_verification (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    record_id TEXT NOT NULL,
    target TEXT NOT NULL,
    verdict TEXT,
    source_tier TEXT,
    source_ref TEXT,
    source_hash TEXT,
    layer_hash TEXT,
    as_of TEXT,
    state TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_verification_kb_id ON idx_verification (kb, id);
CREATE INDEX IF NOT EXISTS idx_verification_state ON idx_verification (state, source_tier, kb);

CREATE TABLE IF NOT EXISTS idx_meta_record (
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    record_id TEXT NOT NULL,
    ts_ns INTEGER NOT NULL,
    kind TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (kb, id, seq)
);
CREATE INDEX IF NOT EXISTS idx_meta_record_ts ON idx_meta_record (ts_ns DESC, kb, id);
CREATE INDEX IF NOT EXISTS idx_meta_record_kb_ts ON idx_meta_record (kb, ts_ns DESC, id);

CREATE TABLE IF NOT EXISTS idx_vec_chunk (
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
CREATE INDEX IF NOT EXISTS idx_vec_chunk_kb_model ON idx_vec_chunk (kb, model_id, id, content_hash);
"#;

impl SqliteIndex {
    pub fn open(db_path: &Path) -> Result<Self, FesError> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed to create cache dir '{}': {err}", parent.display()),
                )
            })?;
        }
        let conn = Connection::open(db_path).map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to open SQLite index '{}': {err}", db_path.display()),
            )
        })?;
        Self::init_conn(conn)
    }

    pub fn open_in_memory() -> Result<Self, FesError> {
        let conn = Connection::open_in_memory().map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to open in-memory SQLite index: {err}"),
            )
        })?;
        Self::init_conn(conn)
    }

    fn init_conn(conn: Connection) -> Result<Self, FesError> {
        conn.execute_batch(
            "PRAGMA busy_timeout = 10000;
             PRAGMA synchronous = NORMAL;",
        )
        .map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to set SQLite connection pragmas: {err}"),
            )
        })?;
        let has_rtree = has_rtree_conn(&conn);
        let expected_ver = if has_rtree { 301i64 } else { 300i64 };
        let current_ver: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap_or(0);
        if current_ver == expected_ver {
            return Ok(Self {
                conn,
                write_tx_count: 0,
            });
        }

        conn.execute_batch("PRAGMA journal_mode = WAL;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to set SQLite WAL pragma: {err}"),
                )
            })?;
        conn.execute_batch(SCHEMA_DDL).map_err(|err| {
            FesError::new(
                ErrorCode::IndexError,
                format!("failed to initialize SQLite index schema: {err}"),
            )
        })?;
        ensure_lease_schema_upgraded(&conn)?;
        ensure_edge_schema_upgraded(&conn)?;
        ensure_entry_mtime_upgraded(&conn)?;
        ensure_entry_date_bounds_upgraded(&conn)?;
        ensure_vec_chunk_schema_upgraded(&conn)?;
        if has_rtree {
            conn.execute_batch(
                "CREATE VIRTUAL TABLE IF NOT EXISTS idx_location_rtree USING rtree(
                    loc_rowid, min_lat, max_lat, min_lon, max_lon
                );",
            )
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to initialize idx_location_rtree: {err}"),
                )
            })?;
        }
        conn.execute_batch(&format!("PRAGMA user_version = {expected_ver};"))
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed to stamp SQLite user_version: {err}"),
                )
            })?;
        Ok(Self {
            conn,
            write_tx_count: 0,
        })
    }

    pub fn has_rtree_support(&self) -> bool {
        has_rtree_conn(&self.conn)
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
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
    }
}

fn has_rtree_conn(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT sqlite_compileoption_used('ENABLE_RTREE')",
        [],
        |r| r.get::<_, i64>(0),
    )
    .map(|v| v != 0)
    .unwrap_or(false)
}

fn ensure_lease_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(idx_lease)")
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
        .filter_map(Result::ok)
        .collect();
    if !cols.iter().any(|c| c == "run_id") {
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

fn ensure_entry_mtime_upgraded(conn: &Connection) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(idx_entry)")
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
        .filter_map(Result::ok)
        .collect();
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
    let mut stmt = conn
        .prepare("PRAGMA table_info(idx_entry)")
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
        .filter_map(Result::ok)
        .collect();
    if !cols.iter().any(|c| c == "date_start_s") {
        conn.execute_batch("ALTER TABLE idx_entry ADD COLUMN date_start_s INTEGER;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed upgrading idx_entry.date_start_s: {err}"),
                )
            })?;
    }
    if !cols.iter().any(|c| c == "date_end_excl_s") {
        conn.execute_batch("ALTER TABLE idx_entry ADD COLUMN date_end_excl_s INTEGER;")
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IndexError,
                    format!("failed upgrading idx_entry.date_end_excl_s: {err}"),
                )
            })?;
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

fn ensure_vec_chunk_schema_upgraded(conn: &Connection) -> Result<(), FesError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(idx_vec_chunk)")
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?;
    let cols: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| FesError::new(ErrorCode::IndexError, err.to_string()))?
        .filter_map(Result::ok)
        .collect();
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
