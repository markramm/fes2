//! The `CREATE TABLE` statements for a new index database. `upgrade.rs` brings a database written
//! by an older version up to this shape.

pub(crate) const SCHEMA_DDL: &str = r#"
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

CREATE TABLE IF NOT EXISTS idx_change (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ts_ms INTEGER NOT NULL,
    kb TEXT NOT NULL,
    id TEXT,
    path TEXT,
    op TEXT NOT NULL,
    actor TEXT NOT NULL,
    layers TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_change_kb_seq ON idx_change (kb, seq);
CREATE INDEX IF NOT EXISTS idx_change_ts ON idx_change (ts_ms);

CREATE TABLE IF NOT EXISTS idx_change_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT OR IGNORE INTO idx_change_meta (key, value) VALUES ('epoch', lower(hex(randomblob(6))));
"#;
