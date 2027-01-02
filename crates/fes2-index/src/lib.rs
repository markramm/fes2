//! The FeS2 index: a SQLite database derived from the Markdown files, and rebuilt from them at
//! any time. Nothing here is the source of truth.
//!
//! - `sync` reads files into the index; `schema` is the database and its upgrades.
//! - `query` answers searches; `neighbors` walks links; `read_ops` and `read_pool` serve reads.
//! - `entry_lookup` finds one entry by its path, or by its id or path in any letter case.
//! - `epistemic` derives each entry's state from its meta records.
//! - `sql_read` runs a query so that a row that cannot be read is an error.
//! - `protocol` holds the typed tables a schema binds fields to.
//! - `vector` is the optional semantic search store (the `semantic` feature).
//! - `recover` moves a damaged database aside so that a new one can be built.
//! - `lease` and `durable_claim_store` hold queue claims, which live beside the index.

mod cache_inspect;
pub mod changes;
mod complete;
mod durable_claim_store;
mod entry_lookup;
pub mod epistemic;
mod fs_scan;
mod fts_backend;
mod index_fallback;
mod lease;
mod meta_read;
mod move_lookup;
pub mod neighbors;
pub mod protocol;
pub mod query;
pub mod read_ops;
pub mod read_pool;
mod record_name;
mod recover;
pub mod schema;
mod sql_read;
pub mod sync;
pub mod vector;

pub use cache_inspect::inspect_cache_db_kb_roots;
pub use changes::{ChangePage, NewChange, ReplayLogPage};
pub use durable_claim_store::IndexedDurableClaim;
pub use epistemic::compute_epistemic_summary;
pub use epistemic::sql::{
    list_entries_with_epistemic_by_types, summarize_kb_counts, KbIndexCounts, QueueEntryRow,
};
pub use fes2_model::{INDEX_SCHEMA_VERSION, INDEX_SCHEMA_VERSION_BASE, LEASE_SCHEMA_VERSION};
pub use fs_scan::{canonical_index_dump, readme_files};
pub use index_fallback::IndexedEntryRecord;
pub use lease::{ClaimLeaseOutcome, HeldLease, LeaseKey};
pub use neighbors::{traverse_neighbors, NeighborsQuery};
pub use protocol::read::haversine_km;
pub use query::graph::{
    find_edge_cycles, find_relation_cycles, list_relation_edges_in_scope, ScopedEdge,
};
pub use query::semantic::SemanticQueryContext;
pub use query::validate::QueryExecCtx;
pub use query::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
};
pub use read_ops::IndexedEntrySummary;
pub use read_pool::{PooledReadIndex, SqliteReadPool, DEFAULT_MAX_IDLE_READERS};
pub use record_name::stored_case_variant;
pub use recover::{index_file_id, set_aside_damaged_index, IndexFileId, MovedIndex};
pub use schema::sql::SqliteIndex;
pub use sync::{KbDiskSource, KbSyncStats};
pub use vector::chunker::{
    chunk_entry_passages, dot_product, dot_product_le_bytes, extract_passage_snippet,
    f32_slice_to_le_bytes, l2_normalize, PassageChunk, DEFAULT_CHUNK_MAX_CHARS,
    DEFAULT_CHUNK_OVERLAP_CHARS,
};
pub use vector::embed as semantic_embed;
#[cfg(feature = "semantic")]
pub use vector::embed::{default_embedder, default_reranker, FastEmbedEmbedder, FastEmbedReranker};
pub use vector::embed::{
    is_production_embedder_initialized, is_production_reranker_initialized, Embedder, HashEmbedder,
    HashReranker, RerankScore, Reranker, DEFAULT_EMBED_DIM, DEFAULT_EMBED_MODEL_ID,
    DEFAULT_RERANK_MODEL_ID, DEFAULT_TAU_COS, STRONG_COS_THRESHOLD,
};
pub use vector::store::{
    find_unembedded_kbs, search_cosine_chunks, sync_kb_embeddings, verify_stored_vector_dimensions,
    SemanticEntryHit, VecSyncStats,
};
