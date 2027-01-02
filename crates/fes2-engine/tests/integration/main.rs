//! Every integration test of `fes2-engine`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.
//! Tests that change environment variables go in `tests/env/main.rs` instead.

#[path = "../artifact_hardening.rs"]
mod artifact_hardening;
#[path = "../cache_and_migrate_path_containment.rs"]
mod cache_and_migrate_path_containment;
#[path = "../case_folded_links.rs"]
mod case_folded_links;
#[path = "../change_feed.rs"]
mod change_feed;
#[path = "../chaos_hardening.rs"]
mod chaos_hardening;
#[path = "../commit_move_delete.rs"]
mod commit_move_delete;
#[path = "../commit_regressions.rs"]
mod commit_regressions;
#[path = "../conformance_neighbors_external.rs"]
mod conformance_neighbors_external;
#[path = "../cross_kb_sync.rs"]
mod cross_kb_sync;
#[path = "../damaged_index_reads.rs"]
mod damaged_index_reads;
#[path = "../damaged_index_sessions.rs"]
mod damaged_index_sessions;
#[path = "../dispatch_rules.rs"]
mod dispatch_rules;
#[path = "../engine_invariants.rs"]
mod engine_invariants;
#[path = "../engine_semantic.rs"]
mod engine_semantic;
#[path = "../engine_semantic_edge_cases.rs"]
mod engine_semantic_edge_cases;
#[path = "../epistemic_graph.rs"]
mod epistemic_graph;
#[path = "../field_sources_regressions.rs"]
mod field_sources_regressions;
#[path = "../frontdoor_static_orient_profiles.rs"]
mod frontdoor_static_orient_profiles;
#[path = "../fts5_and_epistemic_engine.rs"]
mod fts5_and_epistemic_engine;
#[path = "../fts5_epistemic_regressions_engine.rs"]
mod fts5_epistemic_regressions_engine;
#[path = "../ignore_and_type_norm.rs"]
mod ignore_and_type_norm;
#[path = "../ignore_regressions.rs"]
mod ignore_regressions;
#[path = "../init_template_role_profiles.rs"]
mod init_template_role_profiles;
#[path = "../init_templates_and_editorial_queue.rs"]
mod init_templates_and_editorial_queue;
#[path = "../inlined_records_are_never_stale.rs"]
mod inlined_records_are_never_stale;
#[path = "../jcs_and_nested_objects.rs"]
mod jcs_and_nested_objects;
#[path = "../kb_meta_field_hash.rs"]
mod kb_meta_field_hash;
#[path = "../layered_artifacts.rs"]
mod layered_artifacts;
#[path = "../lossless_migrate_oracle.rs"]
mod lossless_migrate_oracle;
#[path = "../lossless_migrate_regressions.rs"]
mod lossless_migrate_regressions;
#[path = "../mapping_record_shapes.rs"]
mod mapping_record_shapes;
#[path = "../meta_inline_block_yaml.rs"]
mod meta_inline_block_yaml;
#[path = "../meta_inline_markers.rs"]
mod meta_inline_markers;
#[path = "../meta_inline_outputs.rs"]
mod meta_inline_outputs;
#[path = "../meta_sha256_anchors.rs"]
mod meta_sha256_anchors;
#[path = "../meta_symlink_utf8.rs"]
mod meta_symlink_utf8;
#[path = "../meta_tolerant_and_delete_boundary.rs"]
mod meta_tolerant_and_delete_boundary;
#[path = "../migrate.rs"]
mod migrate;
#[path = "../migrate_appends_to_ledgers.rs"]
mod migrate_appends_to_ledgers;
#[path = "../migrate_changed_whole_field.rs"]
mod migrate_changed_whole_field;
#[path = "../migrate_meta_ux.rs"]
mod migrate_meta_ux;
#[path = "../migrate_restates_records.rs"]
mod migrate_restates_records;
#[path = "../mounts_and_embeds.rs"]
mod mounts_and_embeds;
#[path = "../move_link_targets.rs"]
mod move_link_targets;
#[path = "../move_rewrites_links.rs"]
mod move_rewrites_links;
#[path = "../moved_records_are_not_checks.rs"]
mod moved_records_are_not_checks;
#[path = "../moved_values_beside_a_timestamp.rs"]
mod moved_values_beside_a_timestamp;
#[path = "../nested_ref_lint_and_graph.rs"]
mod nested_ref_lint_and_graph;
#[path = "../numeric_entry_ids.rs"]
mod numeric_entry_ids;
#[path = "../optin_claims_edges.rs"]
mod optin_claims_edges;
#[path = "../optin_claims_engine.rs"]
mod optin_claims_engine;
#[path = "../orient_budget_and_unpark_answer.rs"]
mod orient_budget_and_unpark_answer;
#[path = "../orient_edge_cases.rs"]
mod orient_edge_cases;
#[path = "../orient_profiles.rs"]
mod orient_profiles;
#[path = "../orient_queue_ux.rs"]
mod orient_queue_ux;
#[path = "../orient_regressions.rs"]
mod orient_regressions;
#[path = "../patch_checks_beside_a_timestamp.rs"]
mod patch_checks_beside_a_timestamp;
#[path = "../patch_copied_checks.rs"]
mod patch_copied_checks;
#[path = "../patch_legacy_validation.rs"]
mod patch_legacy_validation;
#[path = "../protocols_and_claims.rs"]
mod protocols_and_claims;
#[path = "../proviso_archive_resolver.rs"]
mod proviso_archive_resolver;
#[path = "../qualify_links.rs"]
mod qualify_links;
#[path = "../qualify_regressions.rs"]
mod qualify_regressions;
#[path = "../queue_claim_edge_cases.rs"]
mod queue_claim_edge_cases;
#[path = "../queue_claim_gates.rs"]
mod queue_claim_gates;
#[path = "../queue_claim_leases.rs"]
mod queue_claim_leases;
#[path = "../queue_claim_regressions.rs"]
mod queue_claim_regressions;
#[path = "../queue_dates_and_lease_ttl.rs"]
mod queue_dates_and_lease_ttl;
#[path = "../queue_gates_dates.rs"]
mod queue_gates_dates;
#[path = "../queue_lifecycle_dependencies.rs"]
mod queue_lifecycle_dependencies;
#[path = "../queue_orient_init.rs"]
mod queue_orient_init;
#[path = "../queue_polish_engine.rs"]
mod queue_polish_engine;
#[path = "../queue_workflows.rs"]
mod queue_workflows;
#[path = "../queue_write_consistency.rs"]
mod queue_write_consistency;
#[path = "../ref_types_and_unique_while_open.rs"]
mod ref_types_and_unique_while_open;
#[path = "../relative_markdown_links.rs"]
mod relative_markdown_links;
#[path = "../replace_body_cas.rs"]
mod replace_body_cas;
#[path = "../scaling_engine.rs"]
mod scaling_engine;
#[path = "../security_containment_and_authz.rs"]
mod security_containment_and_authz;
#[path = "../security_regressions.rs"]
mod security_regressions;
#[path = "../shadow_orient_lint.rs"]
mod shadow_orient_lint;
#[path = "../shadow_queue_ready_asks.rs"]
mod shadow_queue_ready_asks;
#[path = "../sources_that_share_a_url.rs"]
mod sources_that_share_a_url;
#[path = "../state_rules_dedupe.rs"]
mod state_rules_dedupe;
#[path = "../supersedes_and_meta_list.rs"]
mod supersedes_and_meta_list;
#[path = "../topology_lint.rs"]
mod topology_lint;
#[path = "../unreadable_edge_cases.rs"]
mod unreadable_edge_cases;
#[path = "../unreadable_regressions.rs"]
mod unreadable_regressions;
#[path = "../unreadable_resilience.rs"]
mod unreadable_resilience;
#[path = "../verification_supersede_and_cold_copy.rs"]
mod verification_supersede_and_cold_copy;
#[path = "../worktree_shared_leases.rs"]
mod worktree_shared_leases;
#[path = "../write_lock_and_truncated_cas.rs"]
mod write_lock_and_truncated_cas;
#[path = "../write_through_claims.rs"]
mod write_through_claims;
#[path = "../write_through_edge_cases.rs"]
mod write_through_edge_cases;
