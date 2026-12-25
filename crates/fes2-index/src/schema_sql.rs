use crate::schema_upgrade::{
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
    pub(crate) known_library_kbs: BTreeSet<String>,
}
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
    racy_hash TEXT NOT NULL DEFAULT '',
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
CREATE INDEX IF NOT EXISTS idx_entry_kb_lower_id ON idx_entry (kb, LOWER(id));
CREATE INDEX IF NOT EXISTS idx_entry_kb_lower_rel_path ON idx_entry (kb, LOWER(rel_path));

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
CREATE INDEX IF NOT EXISTS idx_edge_dst_lower ON idx_edge (dst_kb, LOWER(dst_id));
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
    kb_root_key TEXT NOT NULL,
    kb TEXT NOT NULL,
    id TEXT NOT NULL,
    worker_id TEXT NOT NULL,
    run_id TEXT,
    claimed_at TEXT NOT NULL,
    heartbeat_at TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    PRIMARY KEY (kb_root_key, id)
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

CREATE TABLE IF NOT EXISTS idx_durable_claim (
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
CREATE INDEX IF NOT EXISTS idx_durable_claim_kb ON idx_durable_claim (kb, action, expires_at_ns);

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
        Self::open_with_lease_mode(db_path, true)
    }

    /// Opens or initializes the SQLite index without opening, creating, or upgrading `leases.db`.
    ///
    /// Used by read-only and metadata commands that do not inspect lease state so an older binary
    /// can still serve them when another binary has upgraded `leases.db` to a newer schema version.
    pub fn open_without_leases(db_path: &Path) -> Result<Self, FesError> {
        Self::open_with_lease_mode(db_path, false)
    }

    fn open_with_lease_mode(db_path: &Path, open_leases: bool) -> Result<Self, FesError> {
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
                known_library_kbs: BTreeSet::new(),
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
            known_library_kbs: BTreeSet::new(),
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
            known_library_kbs: BTreeSet::new(),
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
