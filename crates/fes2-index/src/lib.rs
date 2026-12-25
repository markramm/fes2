//! SQLite WAL derived index, FTS5/facets, `SearchBackend` seam, and truth-functional epistemic propagation.

mod cache_inspect;
mod complete;
mod durable_claim_store;
pub mod epistemic;
mod epistemic_sql;
mod fs_scan;
mod fts_backend;
mod index_fallback;
mod lease;
mod meta_read;
pub mod neighbors;
pub mod protocol_read;
mod protocol_store;
pub mod query;
mod query_date_sql;
mod query_facets;
pub mod query_graph;
mod query_graph_algo;
mod query_hydrate;
mod query_inline_filters;
mod query_protocol;
mod query_protocol_agg;
mod query_protocol_sql;
pub mod query_semantic;
mod query_sort;
mod query_sql;
mod query_transparency;
mod query_validate;
mod query_validate_protocol;
mod query_where;
pub mod read_ops;
pub mod read_pool;
mod record_name;
pub mod schema_ddl;
mod schema_sql;
mod schema_upgrade;
pub mod semantic_embed;
pub mod sync;
mod sync_entry;
mod sync_links;
mod sync_racy;
pub mod vec_chunker;
pub mod vec_store;

pub use cache_inspect::inspect_cache_db_kb_roots;
pub use durable_claim_store::IndexedDurableClaim;
pub use epistemic::compute_epistemic_summary;
pub use epistemic_sql::{
    list_entries_with_epistemic_by_types, summarize_kb_counts, KbIndexCounts, QueueEntryRow,
};
pub use fes2_model::{INDEX_SCHEMA_VERSION, INDEX_SCHEMA_VERSION_BASE, LEASE_SCHEMA_VERSION};
pub use fs_scan::{canonical_index_dump, readme_files};
pub use index_fallback::IndexedEntryRecord;
pub use lease::{ClaimLeaseOutcome, LeaseKey};
pub use neighbors::{traverse_neighbors, NeighborsQuery};
pub use protocol_read::haversine_km;
pub use query::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
};
pub use query_graph::{
    find_edge_cycles, find_relation_cycles, list_relation_edges_in_scope, ScopedEdge,
};
pub use query_semantic::SemanticQueryContext;
pub use query_validate::QueryExecCtx;
pub use read_ops::IndexedEntrySummary;
pub use read_pool::{PooledReadIndex, SqliteReadPool, DEFAULT_MAX_IDLE_READERS};
pub use record_name::stored_case_variant;
pub use schema_sql::SqliteIndex;
#[cfg(feature = "semantic")]
pub use semantic_embed::{
    default_embedder, default_reranker, FastEmbedEmbedder, FastEmbedReranker,
};
pub use semantic_embed::{
    is_production_embedder_initialized, is_production_reranker_initialized, Embedder, HashEmbedder,
    HashReranker, RerankScore, Reranker, DEFAULT_EMBED_DIM, DEFAULT_EMBED_MODEL_ID,
    DEFAULT_RERANK_MODEL_ID, DEFAULT_TAU_COS, STRONG_COS_THRESHOLD,
};
pub use sync::{KbDiskSource, KbSyncStats};
pub use vec_chunker::{
    chunk_entry_passages, dot_product, dot_product_le_bytes, extract_passage_snippet,
    f32_slice_to_le_bytes, l2_normalize, PassageChunk, DEFAULT_CHUNK_MAX_CHARS,
    DEFAULT_CHUNK_OVERLAP_CHARS,
};
pub use vec_store::{
    find_unembedded_kbs, search_cosine_chunks, sync_kb_embeddings, verify_stored_vector_dimensions,
    SemanticEntryHit, VecSyncStats,
};
