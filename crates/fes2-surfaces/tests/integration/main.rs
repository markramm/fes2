//! Every integration test of `fes2-surfaces`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../adr0055_interop_fixes.rs"]
mod adr0055_interop_fixes;
#[path = "../adr0055_interop_rerun_fixes.rs"]
mod adr0055_interop_rerun_fixes;
#[path = "../agent_json_output.rs"]
mod agent_json_output;
#[path = "../authz_seam_integration.rs"]
mod authz_seam_integration;
#[path = "../cli_integration.rs"]
mod cli_integration;
#[path = "../common/mod.rs"]
mod common;
#[path = "../cutover_cache_gc.rs"]
mod cutover_cache_gc;
#[path = "../cutover_format1_compat.rs"]
mod cutover_format1_compat;
#[path = "../cutover_format1_review_fixes.rs"]
mod cutover_format1_review_fixes;
#[path = "../cutover_format1_strict_and_links.rs"]
mod cutover_format1_strict_and_links;
#[path = "../cutover_meta_and_priority.rs"]
mod cutover_meta_and_priority;
#[path = "../cutover_meta_review_fixes.rs"]
mod cutover_meta_review_fixes;
#[path = "../cutover_sigkill_crash.rs"]
mod cutover_sigkill_crash;
#[path = "../cutover_v1_compat.rs"]
mod cutover_v1_compat;
#[path = "../cutover_v1_compat_review.rs"]
mod cutover_v1_compat_review;
#[path = "../cutover_write_safety.rs"]
mod cutover_write_safety;
#[path = "../cutover_write_through_cli.rs"]
mod cutover_write_through_cli;
#[path = "../ergonomics_integration.rs"]
mod ergonomics_integration;
#[path = "../format_contract_ids_files_titles.rs"]
mod format_contract_ids_files_titles;
#[path = "../frontdoor_static_orient_cli.rs"]
mod frontdoor_static_orient_cli;
#[path = "../hallway_surfaces_polish.rs"]
mod hallway_surfaces_polish;
#[path = "../hardening_write_safety.rs"]
mod hardening_write_safety;
#[path = "../m2a_daemon_mcp_integration.rs"]
mod m2a_daemon_mcp_integration;
#[path = "../m2b2_surfaces_query.rs"]
mod m2b2_surfaces_query;
#[path = "../m2b3_surfaces_graph.rs"]
mod m2b3_surfaces_graph;
#[path = "../m2b4_artifacts_integration.rs"]
mod m2b4_artifacts_integration;
#[path = "../m2b_protocol_slot_lint.rs"]
mod m2b_protocol_slot_lint;
#[path = "../m3_1_surfaces_trial.rs"]
mod m3_1_surfaces_trial;
#[path = "../m3_3_surfaces_orient.rs"]
mod m3_3_surfaces_orient;
#[path = "../m3_4_surfaces_queue.rs"]
mod m3_4_surfaces_queue;
#[path = "../m3_5_cli_edge_cases.rs"]
mod m3_5_cli_edge_cases;
#[path = "../m3_5_cli_ergonomics.rs"]
mod m3_5_cli_ergonomics;
#[path = "../m3_6_surfaces_semantic.rs"]
mod m3_6_surfaces_semantic;
#[path = "../m3_6_surfaces_semantic_edge_cases.rs"]
mod m3_6_surfaces_semantic_edge_cases;
#[path = "../m3_commit_move_delete_cli.rs"]
mod m3_commit_move_delete_cli;
#[path = "../m3_cr2_daemon_routing_and_batch.rs"]
mod m3_cr2_daemon_routing_and_batch;
#[path = "../m3_cr2_daemon_sse_authz.rs"]
mod m3_cr2_daemon_sse_authz;
#[path = "../m3_fts5_and_epistemic_cli.rs"]
mod m3_fts5_and_epistemic_cli;
#[path = "../m3_fts5_epistemic_stage3_cli.rs"]
mod m3_fts5_epistemic_stage3_cli;
#[path = "../m3_guest_write_and_no_env.rs"]
mod m3_guest_write_and_no_env;
#[path = "../m3_hallway_orient_queue_cli.rs"]
mod m3_hallway_orient_queue_cli;
#[path = "../m3_hallway_query_schema_meta_ux.rs"]
mod m3_hallway_query_schema_meta_ux;
#[path = "../m3_hallway_r2_queue_neighbors_timeline.rs"]
mod m3_hallway_r2_queue_neighbors_timeline;
#[path = "../m3_hallway_r2_schema_query_meta_patch_hr.rs"]
mod m3_hallway_r2_schema_query_meta_patch_hr;
#[path = "../m3_hc_daemon_rpc_meta_batch.rs"]
mod m3_hc_daemon_rpc_meta_batch;
#[path = "../m3_import_v1_cli.rs"]
mod m3_import_v1_cli;
#[path = "../m3_large_corpus_daemon.rs"]
mod m3_large_corpus_daemon;
#[path = "../m3_large_corpus_stage3.rs"]
mod m3_large_corpus_stage3;
#[path = "../m3_markdown_queue_and_orient_polish.rs"]
mod m3_markdown_queue_and_orient_polish;
#[path = "../m3_nested_ref_and_schema_help.rs"]
mod m3_nested_ref_and_schema_help;
#[path = "../m3_patcher_cli.rs"]
mod m3_patcher_cli;
#[path = "../m3_qualify_links_cli.rs"]
mod m3_qualify_links_cli;
#[path = "../m3_query_exclusions_batch_and_outline.rs"]
mod m3_query_exclusions_batch_and_outline;
#[path = "../m3_query_outline_edge_cases.rs"]
mod m3_query_outline_edge_cases;
#[path = "../m3_queue_claim_cli_mcp.rs"]
mod m3_queue_claim_cli_mcp;
#[path = "../m3_queue_claim_surfaces_edge_cases.rs"]
mod m3_queue_claim_surfaces_edge_cases;
#[path = "../m3_queue_polish_surfaces.rs"]
mod m3_queue_polish_surfaces;
#[path = "../m3_registry_and_link_cli.rs"]
mod m3_registry_and_link_cli;
#[path = "../m3_security_daemon_edge_cases.rs"]
mod m3_security_daemon_edge_cases;
#[path = "../m3_security_daemon_hardening.rs"]
mod m3_security_daemon_hardening;
#[path = "../m3_security_stage3_daemon.rs"]
mod m3_security_stage3_daemon;
#[path = "../m3_shadow_orient_text.rs"]
mod m3_shadow_orient_text;
#[path = "../m3_terminal_sanitize_and_non_tty.rs"]
mod m3_terminal_sanitize_and_non_tty;
#[path = "../m3_terminal_sanitize_edges.rs"]
mod m3_terminal_sanitize_edges;
#[path = "../m3_unreadable_cli.rs"]
mod m3_unreadable_cli;
#[path = "../m3_unreadable_stage3_cli.rs"]
mod m3_unreadable_stage3_cli;
#[path = "../m3_upstream_friction_fixes.rs"]
mod m3_upstream_friction_fixes;
#[path = "../m3_upstream_review_fixes.rs"]
mod m3_upstream_review_fixes;
#[path = "../m4_adopt_cli.rs"]
mod m4_adopt_cli;
#[path = "../m4_agent_format_pull_orient_pulse.rs"]
mod m4_agent_format_pull_orient_pulse;
#[path = "../m4_assets_and_vibecheck.rs"]
mod m4_assets_and_vibecheck;
#[path = "../m4_leases_watch_and_daemons_registry.rs"]
mod m4_leases_watch_and_daemons_registry;
#[path = "../m4_pack_cards_and_convergence_record.rs"]
mod m4_pack_cards_and_convergence_record;
#[path = "../m4_param_parity_matrix.rs"]
mod m4_param_parity_matrix;
#[path = "../m4_pulse_lease_activity.rs"]
mod m4_pulse_lease_activity;
#[path = "../m4_replace_body_surfaces.rs"]
mod m4_replace_body_surfaces;
#[path = "../m4_semantic_min_score_surfaces.rs"]
mod m4_semantic_min_score_surfaces;
#[path = "../m4_stale_diff_and_proviso_rpc.rs"]
mod m4_stale_diff_and_proviso_rpc;
#[path = "../m4_user_kb_compat_corpus.rs"]
mod m4_user_kb_compat_corpus;
#[path = "../m4_versioning_and_cli_help.rs"]
mod m4_versioning_and_cli_help;
#[path = "../mcp_batch_get_and_lint_limit.rs"]
mod mcp_batch_get_and_lint_limit;
#[path = "../mcp_read_only_and_feedback_guard.rs"]
mod mcp_read_only_and_feedback_guard;
#[path = "../meta_format_conformance.rs"]
mod meta_format_conformance;
#[path = "../path_ids_and_letter_case.rs"]
mod path_ids_and_letter_case;
#[path = "../proviso_contract_integration.rs"]
mod proviso_contract_integration;
#[path = "../queue_commit_integration.rs"]
mod queue_commit_integration;
#[path = "../v010_silent_answers.rs"]
mod v010_silent_answers;
#[path = "../w1d_cli_flags_and_skills.rs"]
mod w1d_cli_flags_and_skills;
#[path = "../w1d_serve_mcp_cli.rs"]
mod w1d_serve_mcp_cli;
#[path = "../w2_migrate_cli.rs"]
mod w2_migrate_cli;
#[path = "../wave_a_get_no_fields.rs"]
mod wave_a_get_no_fields;
#[path = "../wave_a_query_errors_surfaces.rs"]
mod wave_a_query_errors_surfaces;
#[path = "../wave_b_cli_ergonomics.rs"]
mod wave_b_cli_ergonomics;
#[path = "../wave_b_cli_ergonomics_edges.rs"]
mod wave_b_cli_ergonomics_edges;
#[path = "../wave_b_mcp_action_matrix.rs"]
mod wave_b_mcp_action_matrix;
#[path = "../wave_b_mcp_complete_loop.rs"]
mod wave_b_mcp_complete_loop;
#[path = "../wave_b_mcp_validation_auth_skills.rs"]
mod wave_b_mcp_validation_auth_skills;
#[path = "../wave_b_optin_claims_surfaces.rs"]
mod wave_b_optin_claims_surfaces;
#[path = "../wave_c_frontdoor_demo.rs"]
mod wave_c_frontdoor_demo;
#[path = "../wave_c_human_completions_tty.rs"]
mod wave_c_human_completions_tty;
#[path = "../wave_c_human_review_edges.rs"]
mod wave_c_human_review_edges;
#[path = "../wave_c_human_status_edit.rs"]
mod wave_c_human_status_edit;
#[path = "../wave_c_serve_review_edges.rs"]
mod wave_c_serve_review_edges;
#[path = "../wave_c_serve_sse_and_seams.rs"]
mod wave_c_serve_sse_and_seams;
#[path = "../wave_c_serve_ui_inspector.rs"]
mod wave_c_serve_ui_inspector;
#[path = "../wave_e_daemon_notify_wal.rs"]
mod wave_e_daemon_notify_wal;
#[path = "../wave_e_http_review_fixes.rs"]
mod wave_e_http_review_fixes;
#[path = "../wave_e_http_ui_surface.rs"]
mod wave_e_http_ui_surface;
#[path = "../wave_e_mcp_error_hygiene.rs"]
mod wave_e_mcp_error_hygiene;
#[path = "../wave_e_pi_skill_and_exits.rs"]
mod wave_e_pi_skill_and_exits;
#[path = "../wave_e_tier0_review_fixes.rs"]
mod wave_e_tier0_review_fixes;
