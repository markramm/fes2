//! Every integration test of `fes2-index`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../m2b1_protocol_edge_cases.rs"]
mod m2b1_protocol_edge_cases;
#[path = "../m2b1_protocol_projections.rs"]
mod m2b1_protocol_projections;
#[path = "../m2b2_query_algebra.rs"]
mod m2b2_query_algebra;
#[path = "../m2b2_query_algebra_edges.rs"]
mod m2b2_query_algebra_edges;
#[path = "../m2b3_graph_edge_cases.rs"]
mod m2b3_graph_edge_cases;
#[path = "../m2b3_graph_edges.rs"]
mod m2b3_graph_edges;
#[path = "../m3_5_mtime_migration.rs"]
mod m3_5_mtime_migration;
#[path = "../m3_6_semantic_edge_cases.rs"]
mod m3_6_semantic_edge_cases;
#[path = "../m3_6_semantic_search.rs"]
mod m3_6_semantic_search;
#[path = "../m3_6_stage3_fixes.rs"]
mod m3_6_stage3_fixes;
#[path = "../m3_cold_review2_epistemic_and_polish.rs"]
mod m3_cold_review2_epistemic_and_polish;
#[path = "../m3_cold_review2_sync_safety.rs"]
mod m3_cold_review2_sync_safety;
#[path = "../m3_epistemic_enforcement.rs"]
mod m3_epistemic_enforcement;
#[path = "../m3_fts5_epistemic_stage3.rs"]
mod m3_fts5_epistemic_stage3;
#[path = "../m3_fts5_phrase_alias.rs"]
mod m3_fts5_phrase_alias;
#[path = "../m3_hc_utf8_resilience.rs"]
mod m3_hc_utf8_resilience;
#[path = "../m3_large_corpus_index.rs"]
mod m3_large_corpus_index;
#[path = "../m3_large_corpus_query_parity.rs"]
mod m3_large_corpus_query_parity;
#[path = "../m3_large_corpus_stage3.rs"]
mod m3_large_corpus_stage3;
#[path = "../m3_large_corpus_sync_upgrade.rs"]
mod m3_large_corpus_sync_upgrade;
#[path = "../m3_meta_tolerant_sync_and_delete_boundary.rs"]
mod m3_meta_tolerant_sync_and_delete_boundary;
#[path = "../m3_nested_ref_edges.rs"]
mod m3_nested_ref_edges;
#[path = "../m3_subday_since_date_handling.rs"]
mod m3_subday_since_date_handling;
#[path = "../m3_symmetric_graph.rs"]
mod m3_symmetric_graph;
#[path = "../m3_symmetric_graph_cross_kb.rs"]
mod m3_symmetric_graph_cross_kb;
#[path = "../m4_incoming_link_labels.rs"]
mod m4_incoming_link_labels;
#[path = "../m4_semantic_min_score.rs"]
mod m4_semantic_min_score;
#[path = "../read_pool_concurrency.rs"]
mod read_pool_concurrency;
#[path = "../rebuild_oracle.rs"]
mod rebuild_oracle;
#[path = "../sync_racy_mtime.rs"]
mod sync_racy_mtime;
#[path = "../w1a_index_neighbors.rs"]
mod w1a_index_neighbors;
#[path = "../w1b_query_search.rs"]
mod w1b_query_search;
#[path = "../wave_a_query_errors.rs"]
mod wave_a_query_errors;
#[path = "../wave_a_query_errors_edges.rs"]
mod wave_a_query_errors_edges;
#[path = "../wave_d_scaling_query.rs"]
mod wave_d_scaling_query;
#[path = "../wave_d_scaling_sync.rs"]
mod wave_d_scaling_sync;
