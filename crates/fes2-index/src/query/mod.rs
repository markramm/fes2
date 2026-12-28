//! Queries: text search, filters, facets, graph and protocol predicates, and what each query did
//! not cover.

pub(crate) mod date_sql;
pub(crate) mod facets;
pub mod graph;
pub(crate) mod graph_algo;
pub(crate) mod hydrate;
pub(crate) mod inline_filters;
pub(crate) mod planner;
pub(crate) mod protocol;
pub(crate) mod protocol_agg;
pub(crate) mod protocol_sql;
pub(crate) mod quantity_agg;
pub mod semantic;
pub(crate) mod sort;
pub(crate) mod sql;
pub(crate) mod transparency;
pub(crate) mod validate;
pub(crate) mod validate_protocol;
pub(crate) mod where_clause;

pub use planner::{
    FtsSearchBackend, LexicalCandidate, LexicalSearchResult, QueryPlanner, SearchBackend,
};
