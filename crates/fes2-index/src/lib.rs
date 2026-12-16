//! SQLite WAL derived index, FTS5/facets, `SearchBackend` seam, and truth-functional epistemic propagation.

pub mod epistemic;
mod fs_scan;
mod fts_backend;
mod lease;
pub mod neighbors;
pub mod protocol_read;
mod protocol_store;
pub mod query;
mod query_facets;
mod query_protocol;
mod query_protocol_agg;
mod query_protocol_sql;
mod query_where;
pub mod read_ops;
pub mod schema_sql;
pub mod sync;
mod sync_entry;

pub use epistemic::compute_epistemic_summary;
pub use fs_scan::canonical_index_dump;
pub use neighbors::{traverse_neighbors, NeighborsQuery};
pub use protocol_read::haversine_km;
pub use query::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
};
pub use read_ops::IndexedEntrySummary;
pub use schema_sql::SqliteIndex;
pub use sync::{KbDiskSource, KbSyncStats};
