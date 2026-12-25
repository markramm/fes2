//! Every integration test of `fes2-engine`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.
//! Tests that change environment variables go in `tests/env/main.rs` instead.

#[path = "../conformance_neighbors_external.rs"]
mod conformance_neighbors_external;
#[path = "../cutover_dispatch_rules.rs"]
mod cutover_dispatch_rules;
#[path = "../cutover_write_through_claims.rs"]
mod cutover_write_through_claims;
#[path = "../cutover_write_through_edge_cases.rs"]
mod cutover_write_through_edge_cases;
#[path = "../engine_invariants.rs"]
mod engine_invariants;
#[path = "../frontdoor_static_orient_profiles.rs"]
mod frontdoor_static_orient_profiles;
#[path = "../hallway_polish.rs"]
mod hallway_polish;
#[path = "../m2b3_topology_lint.rs"]
mod m2b3_topology_lint;
#[path = "../m2b4_layered_artifacts.rs"]
mod m2b4_layered_artifacts;
#[path = "../m2b4_review_hardening.rs"]
mod m2b4_review_hardening;
#[path = "../m3_1_stage3_fixes.rs"]
mod m3_1_stage3_fixes;
#[path = "../m3_1_trial_readiness.rs"]
mod m3_1_trial_readiness;
#[path = "../m3_2_stage3_fixes.rs"]
mod m3_2_stage3_fixes;
#[path = "../m3_2_state_rules_dedupe.rs"]
mod m3_2_state_rules_dedupe;
#[path = "../m3_3_orient_edge_cases.rs"]
mod m3_3_orient_edge_cases;
#[path = "../m3_3_orient_profiles.rs"]
mod m3_3_orient_profiles;
#[path = "../m3_3_stage3_fixes.rs"]
mod m3_3_stage3_fixes;
#[path = "../m3_4_queue_workflows.rs"]
mod m3_4_queue_workflows;
#[path = "../m3_4_stage3_fixes.rs"]
mod m3_4_stage3_fixes;
#[path = "../m3_6_engine_semantic.rs"]
mod m3_6_engine_semantic;
#[path = "../m3_6_engine_semantic_edge_cases.rs"]
mod m3_6_engine_semantic_edge_cases;
#[path = "../m3_case_folded_links.rs"]
mod m3_case_folded_links;
#[path = "../m3_cold_review2_cache_migrate.rs"]
mod m3_cold_review2_cache_migrate;
#[path = "../m3_cold_review2_queue_write.rs"]
mod m3_cold_review2_queue_write;
#[path = "../m3_commit_move_delete.rs"]
mod m3_commit_move_delete;
#[path = "../m3_commit_stage3.rs"]
mod m3_commit_stage3;
#[path = "../m3_cr2_cross_kb_sync.rs"]
mod m3_cr2_cross_kb_sync;
#[path = "../m3_fts5_and_epistemic_engine.rs"]
mod m3_fts5_and_epistemic_engine;
#[path = "../m3_fts5_epistemic_stage3_engine.rs"]
mod m3_fts5_epistemic_stage3_engine;
#[path = "../m3_hallway_ab_review_fixes.rs"]
mod m3_hallway_ab_review_fixes;
#[path = "../m3_hallway_migrate_meta_ux.rs"]
mod m3_hallway_migrate_meta_ux;
#[path = "../m3_hallway_orient_queue_ux.rs"]
mod m3_hallway_orient_queue_ux;
#[path = "../m3_hc_meta_symlink_utf8.rs"]
mod m3_hc_meta_symlink_utf8;
#[path = "../m3_hc_queue_gates_dates.rs"]
mod m3_hc_queue_gates_dates;
#[path = "../m3_ignore_and_type_norm.rs"]
mod m3_ignore_and_type_norm;
#[path = "../m3_ignore_stage3_fixes.rs"]
mod m3_ignore_stage3_fixes;
#[path = "../m3_lossless_migrate_oracle.rs"]
mod m3_lossless_migrate_oracle;
#[path = "../m3_lossless_migrate_stage3.rs"]
mod m3_lossless_migrate_stage3;
#[path = "../m3_meta_tolerant_and_delete_boundary.rs"]
mod m3_meta_tolerant_and_delete_boundary;
#[path = "../m3_nested_ref_lint_and_graph.rs"]
mod m3_nested_ref_lint_and_graph;
#[path = "../m3_patch_legacy_validation.rs"]
mod m3_patch_legacy_validation;
#[path = "../m3_qualify_links.rs"]
mod m3_qualify_links;
#[path = "../m3_qualify_stage3.rs"]
mod m3_qualify_stage3;
#[path = "../m3_queue_claim_edge_cases.rs"]
mod m3_queue_claim_edge_cases;
#[path = "../m3_queue_claim_gates.rs"]
mod m3_queue_claim_gates;
#[path = "../m3_queue_claim_leases.rs"]
mod m3_queue_claim_leases;
#[path = "../m3_queue_claim_stage3.rs"]
mod m3_queue_claim_stage3;
#[path = "../m3_queue_polish_engine.rs"]
mod m3_queue_polish_engine;
#[path = "../m3_security_containment_and_authz.rs"]
mod m3_security_containment_and_authz;
#[path = "../m3_security_stage3_fixes.rs"]
mod m3_security_stage3_fixes;
#[path = "../m3_shadow_orient_lint.rs"]
mod m3_shadow_orient_lint;
#[path = "../m3_shadow_queue_ready_asks.rs"]
mod m3_shadow_queue_ready_asks;
#[path = "../m3_unreadable_edge_cases.rs"]
mod m3_unreadable_edge_cases;
#[path = "../m3_unreadable_resilience.rs"]
mod m3_unreadable_resilience;
#[path = "../m3_unreadable_stage3.rs"]
mod m3_unreadable_stage3;
#[path = "../m3_worktree_shared_leases.rs"]
mod m3_worktree_shared_leases;
#[path = "../m3_write_lock_and_truncated_cas.rs"]
mod m3_write_lock_and_truncated_cas;
#[path = "../m4_replace_body_cas.rs"]
mod m4_replace_body_cas;
#[path = "../m4_v011_review_fixes.rs"]
mod m4_v011_review_fixes;
#[path = "../proviso_archive_resolver.rs"]
mod proviso_archive_resolver;
#[path = "../queue_lifecycle_dependencies.rs"]
mod queue_lifecycle_dependencies;
#[path = "../w1a_epistemic_graph.rs"]
mod w1a_epistemic_graph;
#[path = "../w1c_queue_orient_init.rs"]
mod w1c_queue_orient_init;
#[path = "../w2_migrate.rs"]
mod w2_migrate;
#[path = "../wave_a_chaos_hardening.rs"]
mod wave_a_chaos_hardening;
#[path = "../wave_b_optin_claims_edges.rs"]
mod wave_b_optin_claims_edges;
#[path = "../wave_b_optin_claims_engine.rs"]
mod wave_b_optin_claims_engine;
#[path = "../wave_d_jcs_and_nested_objects.rs"]
mod wave_d_jcs_and_nested_objects;
#[path = "../wave_d_meta_inline_block_yaml.rs"]
mod wave_d_meta_inline_block_yaml;
#[path = "../wave_d_protocols_and_claims.rs"]
mod wave_d_protocols_and_claims;
#[path = "../wave_d_review_regressions.rs"]
mod wave_d_review_regressions;
#[path = "../wave_d_scaling_engine.rs"]
mod wave_d_scaling_engine;
#[path = "../wave_e_mounts_and_embeds.rs"]
mod wave_e_mounts_and_embeds;
