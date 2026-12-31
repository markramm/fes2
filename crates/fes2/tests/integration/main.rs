//! Every integration test of `fes2`, built as one program to save link time and disk.
//!
//! Declare each new file under `tests/` here. `scripts/check-code-health` fails if one is missing.

#[path = "../adopt_cli.rs"]
mod adopt_cli;
#[path = "../adr0055_interop_fixes.rs"]
mod adr0055_interop_fixes;
#[path = "../adr0055_interop_rerun_fixes.rs"]
mod adr0055_interop_rerun_fixes;
#[path = "../agent_format_pull_orient_pulse.rs"]
mod agent_format_pull_orient_pulse;
#[path = "../agent_json_output.rs"]
mod agent_json_output;
#[path = "../artifacts_integration.rs"]
mod artifacts_integration;
#[path = "../assets_and_vibecheck.rs"]
mod assets_and_vibecheck;
#[path = "../authz_seam_integration.rs"]
mod authz_seam_integration;
#[path = "../cache_gc.rs"]
mod cache_gc;
#[path = "../change_feed_live_seq.rs"]
mod change_feed_live_seq;
#[path = "../change_feed_replay.rs"]
mod change_feed_replay;
#[path = "../change_feed_surfaces.rs"]
mod change_feed_surfaces;
#[path = "../cli_edge_cases.rs"]
mod cli_edge_cases;
#[path = "../cli_editorial_and_skill_install.rs"]
mod cli_editorial_and_skill_install;
#[path = "../cli_ergonomics.rs"]
mod cli_ergonomics;
#[path = "../cli_ergonomics_edges.rs"]
mod cli_ergonomics_edges;
#[path = "../cli_flags_and_skills.rs"]
mod cli_flags_and_skills;
#[path = "../cli_hints_and_guides.rs"]
mod cli_hints_and_guides;
#[path = "../cli_integration.rs"]
mod cli_integration;
#[path = "../cli_registry_and_templates.rs"]
mod cli_registry_and_templates;
#[path = "../commit_move_delete_cli.rs"]
mod commit_move_delete_cli;
#[path = "../common/mod.rs"]
mod common;
#[path = "../completions_and_status_regressions.rs"]
mod completions_and_status_regressions;
#[path = "../daemon_mcp_integration.rs"]
mod daemon_mcp_integration;
#[path = "../daemon_nearest_kb.rs"]
mod daemon_nearest_kb;
#[path = "../daemon_notify_wal.rs"]
mod daemon_notify_wal;
#[path = "../daemon_routing_and_batch.rs"]
mod daemon_routing_and_batch;
#[path = "../daemon_rpc_meta_batch.rs"]
mod daemon_rpc_meta_batch;
#[path = "../daemon_socket_sessions.rs"]
mod daemon_socket_sessions;
#[path = "../daemon_sse_authz.rs"]
mod daemon_sse_authz;
#[path = "../damaged_index.rs"]
mod damaged_index;
#[path = "../ergonomics_integration.rs"]
mod ergonomics_integration;
#[path = "../format1_compat.rs"]
mod format1_compat;
#[path = "../format1_regressions.rs"]
mod format1_regressions;
#[path = "../format1_strict_and_links.rs"]
mod format1_strict_and_links;
#[path = "../format_contract_ids_files_titles.rs"]
mod format_contract_ids_files_titles;
#[path = "../frontdoor_demo.rs"]
mod frontdoor_demo;
#[path = "../frontdoor_static_orient_cli.rs"]
mod frontdoor_static_orient_cli;
#[path = "../fts5_and_epistemic_cli.rs"]
mod fts5_and_epistemic_cli;
#[path = "../fts5_epistemic_regressions_cli.rs"]
mod fts5_epistemic_regressions_cli;
#[path = "../get_no_fields.rs"]
mod get_no_fields;
#[path = "../graph_visit_cap.rs"]
mod graph_visit_cap;
#[path = "../guest_write_and_no_env.rs"]
mod guest_write_and_no_env;
#[path = "../hardening_write_safety.rs"]
mod hardening_write_safety;
#[path = "../http_regressions.rs"]
mod http_regressions;
#[path = "../http_ui_surface.rs"]
mod http_ui_surface;
#[path = "../human_completions_tty.rs"]
mod human_completions_tty;
#[path = "../human_status_edit.rs"]
mod human_status_edit;
#[path = "../import_v1_cli.rs"]
mod import_v1_cli;
#[path = "../index_read_errors.rs"]
mod index_read_errors;
#[path = "../large_corpus_daemon.rs"]
mod large_corpus_daemon;
#[path = "../large_corpus_regressions.rs"]
mod large_corpus_regressions;
#[path = "../leases_watch_and_daemons_registry.rs"]
mod leases_watch_and_daemons_registry;
#[path = "../link_replace_body_and_proviso_regressions.rs"]
mod link_replace_body_and_proviso_regressions;
#[path = "../markdown_queue_and_orient_polish.rs"]
mod markdown_queue_and_orient_polish;
#[path = "../mcp_action_matrix.rs"]
mod mcp_action_matrix;
#[path = "../mcp_batch_get_and_lint_limit.rs"]
mod mcp_batch_get_and_lint_limit;
#[path = "../mcp_complete_loop.rs"]
mod mcp_complete_loop;
#[path = "../mcp_error_hygiene.rs"]
mod mcp_error_hygiene;
#[path = "../mcp_http_transport.rs"]
mod mcp_http_transport;
#[path = "../mcp_read_only_and_feedback_guard.rs"]
mod mcp_read_only_and_feedback_guard;
#[path = "../mcp_validation_auth_skills.rs"]
mod mcp_validation_auth_skills;
#[path = "../meta_and_priority.rs"]
mod meta_and_priority;
#[path = "../meta_format_conformance.rs"]
mod meta_format_conformance;
#[path = "../meta_format_regressions.rs"]
mod meta_format_regressions;
#[path = "../migrate_cli.rs"]
mod migrate_cli;
#[path = "../nested_ref_and_schema_help.rs"]
mod nested_ref_and_schema_help;
#[path = "../optin_claims_surfaces.rs"]
mod optin_claims_surfaces;
#[path = "../orient_queue_cli.rs"]
mod orient_queue_cli;
#[path = "../pack_cards_and_convergence_record.rs"]
mod pack_cards_and_convergence_record;
#[path = "../param_parity_matrix.rs"]
mod param_parity_matrix;
#[path = "../patcher_cli.rs"]
mod patcher_cli;
#[path = "../path_ids_and_letter_case.rs"]
mod path_ids_and_letter_case;
#[path = "../pi_skill_and_exits.rs"]
mod pi_skill_and_exits;
#[path = "../protocol_slot_lint.rs"]
mod protocol_slot_lint;
#[path = "../proviso_and_library_friction.rs"]
mod proviso_and_library_friction;
#[path = "../proviso_and_timeline_regressions.rs"]
mod proviso_and_timeline_regressions;
#[path = "../proviso_contract_integration.rs"]
mod proviso_contract_integration;
#[path = "../pulse_lease_activity.rs"]
mod pulse_lease_activity;
#[path = "../qualify_links_cli.rs"]
mod qualify_links_cli;
#[path = "../query_errors_surfaces.rs"]
mod query_errors_surfaces;
#[path = "../query_exclusions_batch_and_outline.rs"]
mod query_exclusions_batch_and_outline;
#[path = "../query_outline_edge_cases.rs"]
mod query_outline_edge_cases;
#[path = "../query_schema_meta_ux.rs"]
mod query_schema_meta_ux;
#[path = "../queue_claim_cli_mcp.rs"]
mod queue_claim_cli_mcp;
#[path = "../queue_claim_surfaces_edge_cases.rs"]
mod queue_claim_surfaces_edge_cases;
#[path = "../queue_commit_integration.rs"]
mod queue_commit_integration;
#[path = "../queue_neighbors_timeline.rs"]
mod queue_neighbors_timeline;
#[path = "../queue_polish_surfaces.rs"]
mod queue_polish_surfaces;
#[path = "../refuse_missing_directory.rs"]
mod refuse_missing_directory;
#[path = "../registry_and_link_cli.rs"]
mod registry_and_link_cli;
#[path = "../replace_body_surfaces.rs"]
mod replace_body_surfaces;
#[path = "../schema_query_meta_patch_hr.rs"]
mod schema_query_meta_patch_hr;
#[path = "../security_daemon_edge_cases.rs"]
mod security_daemon_edge_cases;
#[path = "../security_daemon_hardening.rs"]
mod security_daemon_hardening;
#[path = "../security_regressions_daemon.rs"]
mod security_regressions_daemon;
#[path = "../semantic_min_score_surfaces.rs"]
mod semantic_min_score_surfaces;
#[path = "../serve_mcp_cli.rs"]
mod serve_mcp_cli;
#[path = "../serve_regressions.rs"]
mod serve_regressions;
#[path = "../serve_sse_and_seams.rs"]
mod serve_sse_and_seams;
#[path = "../serve_ui_inspector.rs"]
mod serve_ui_inspector;
#[path = "../shadow_orient_text.rs"]
mod shadow_orient_text;
#[path = "../sigkill_crash.rs"]
mod sigkill_crash;
#[path = "../silent_answers.rs"]
mod silent_answers;
#[path = "../stale_diff_and_proviso_rpc.rs"]
mod stale_diff_and_proviso_rpc;
#[path = "../supersedes_cli_and_daemon_defaults.rs"]
mod supersedes_cli_and_daemon_defaults;
#[path = "../surfaces_graph.rs"]
mod surfaces_graph;
#[path = "../surfaces_orient.rs"]
mod surfaces_orient;
#[path = "../surfaces_query.rs"]
mod surfaces_query;
#[path = "../surfaces_queue.rs"]
mod surfaces_queue;
#[path = "../surfaces_semantic.rs"]
mod surfaces_semantic;
#[path = "../surfaces_semantic_edge_cases.rs"]
mod surfaces_semantic_edge_cases;
#[path = "../sync_embed_killed.rs"]
mod sync_embed_killed;
#[path = "../terminal_sanitize_and_non_tty.rs"]
mod terminal_sanitize_and_non_tty;
#[path = "../terminal_sanitize_edges.rs"]
mod terminal_sanitize_edges;
#[path = "../unreadable_cli.rs"]
mod unreadable_cli;
#[path = "../unreadable_entry_cli.rs"]
mod unreadable_entry_cli;
#[path = "../unreadable_regressions_cli.rs"]
mod unreadable_regressions_cli;
#[path = "../user_kb_compat_corpus.rs"]
mod user_kb_compat_corpus;
#[path = "../v1_compat.rs"]
mod v1_compat;
#[path = "../v1_compat_regressions.rs"]
mod v1_compat_regressions;
#[path = "../versioning_and_cli_help.rs"]
mod versioning_and_cli_help;
#[path = "../write_default_kb.rs"]
mod write_default_kb;
#[path = "../write_safety.rs"]
mod write_safety;
#[path = "../write_through_cli.rs"]
mod write_through_cli;
