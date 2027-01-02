//! Every integration test of `fes2-index`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../epistemic_enforcement.rs"]
mod epistemic_enforcement;
#[path = "../epistemic_parity_and_rtree_upgrade.rs"]
mod epistemic_parity_and_rtree_upgrade;
#[path = "../fts5_epistemic_regressions.rs"]
mod fts5_epistemic_regressions;
#[path = "../fts5_phrase_alias.rs"]
mod fts5_phrase_alias;
#[path = "../graph_edge_cases.rs"]
mod graph_edge_cases;
#[path = "../graph_edges.rs"]
mod graph_edges;
#[path = "../incoming_link_labels.rs"]
mod incoming_link_labels;
#[path = "../index_neighbors.rs"]
mod index_neighbors;
#[path = "../large_corpus_index.rs"]
mod large_corpus_index;
#[path = "../large_corpus_query_parity.rs"]
mod large_corpus_query_parity;
#[path = "../large_corpus_regressions.rs"]
mod large_corpus_regressions;
#[path = "../large_corpus_sync_upgrade.rs"]
mod large_corpus_sync_upgrade;
#[path = "../meta_tolerant_sync_and_delete_boundary.rs"]
mod meta_tolerant_sync_and_delete_boundary;
#[path = "../mtime_migration.rs"]
mod mtime_migration;
#[path = "../nested_ref_edges.rs"]
mod nested_ref_edges;
#[path = "../numeric_id_upgrade.rs"]
mod numeric_id_upgrade;
#[path = "../protocol_edge_cases.rs"]
mod protocol_edge_cases;
#[path = "../protocol_projections.rs"]
mod protocol_projections;
#[path = "../query_algebra.rs"]
mod query_algebra;
#[path = "../query_algebra_edges.rs"]
mod query_algebra_edges;
#[path = "../query_errors.rs"]
mod query_errors;
#[path = "../query_errors_edges.rs"]
mod query_errors_edges;
#[path = "../query_search.rs"]
mod query_search;
#[path = "../read_pool_concurrency.rs"]
mod read_pool_concurrency;
#[path = "../rebuild_oracle.rs"]
mod rebuild_oracle;
#[path = "../rebuild_when_item_checks_are_kept_apart.rs"]
mod rebuild_when_item_checks_are_kept_apart;
#[path = "../rebuild_when_source_matching_changes.rs"]
mod rebuild_when_source_matching_changes;
#[path = "../scaling_query.rs"]
mod scaling_query;
#[path = "../scaling_sync.rs"]
mod scaling_sync;
#[path = "../semantic_edge_cases.rs"]
mod semantic_edge_cases;
#[path = "../semantic_min_score.rs"]
mod semantic_min_score;
#[path = "../semantic_regressions.rs"]
mod semantic_regressions;
#[path = "../semantic_resume.rs"]
mod semantic_resume;
#[path = "../semantic_search.rs"]
mod semantic_search;
#[path = "../subday_since_date_handling.rs"]
mod subday_since_date_handling;
#[path = "../symmetric_graph.rs"]
mod symmetric_graph;
#[path = "../symmetric_graph_cross_kb.rs"]
mod symmetric_graph_cross_kb;
#[path = "../sync_racy_mtime.rs"]
mod sync_racy_mtime;
#[path = "../sync_safety.rs"]
mod sync_safety;
#[path = "../utf8_resilience.rs"]
mod utf8_resilience;
