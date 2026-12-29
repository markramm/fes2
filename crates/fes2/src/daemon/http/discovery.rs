//! `GET /api/v2` lists the routes and RPC operations. `GET /api/v2/schema.json` returns the JSON
//! Schema of the API.

use crate::daemon::http::wire::{write_json_response, write_raw_response, HttpStream};
use crate::daemon::DaemonState;
use crate::mcp::schemas::tool_definitions;
use fes2_model::{
    Principal, Request, DEPRECATION_HEADERS, HTTP_API_VERSION, INDEX_SCHEMA_VERSION,
    KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN, MCP_PROTOCOL_VERSION, MCP_TOOL_CONTRACT_VERSION,
    SUPPORTED_HTTP_API_VERSIONS,
};
use serde_json::{json, Value};

pub(crate) fn handle_api_discovery(
    stream: &mut HttpStream,
    state: &DaemonState,
    principal: &Principal,
    validated_origin: Option<&str>,
) {
    let mounted_kbs = state.read_session.mounted_kbs_for(principal);
    write_json_response(
        stream,
        200,
        "OK",
        &json!({
            "ok": true,
            "library": state.library_name,
            "kbs": mounted_kbs,
            "api_version": HTTP_API_VERSION,
            "supported_api_versions": SUPPORTED_HTTP_API_VERSIONS,
            "binary_version": env!("CARGO_PKG_VERSION"),
            "kb_schema_version_range": {
                "min": KB_SCHEMA_VERSION_MIN,
                "max": KB_SCHEMA_VERSION_MAX
            },
            "index_schema_version": INDEX_SCHEMA_VERSION,
            "mcp_protocol_version": MCP_PROTOCOL_VERSION,
            "mcp_tool_contract_version": MCP_TOOL_CONTRACT_VERSION,
            "mcp_tool_count": tool_definitions().len(),
            "features": {
                "semantic": cfg!(feature = "semantic"),
                "assets": true,
                "batch_rpc": true,
                "sse_replay": true,
                "layered_artifacts": true,
                "inspector": true
            },
            "deprecation_policy": {
                "additive_within_major": true,
                "breaking_uses_new_prefix": "/api/v3",
                "headers": DEPRECATION_HEADERS
            },
            "routes": [
                { "method": "GET", "path": "/", "auth": "loopback_inspector_shell" },
                { "method": "POST", "path": "/auth/session", "auth": "bearer_or_json_body" },
                { "method": "POST", "path": "/auth/logout", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2/whoami", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2/health", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2/schema.json", "auth": "bearer_or_cookie" },
                { "method": "POST", "path": "/api/v2/rpc", "auth": "bearer_or_cookie" },
                { "method": "POST", "path": "/api/v2/rpc/batch", "auth": "bearer_or_cookie", "max_batch_size": 64 },
                { "method": "GET", "path": "/api/v2/events", "auth": "bearer_or_cookie", "query": ["kb", "since_seq"], "headers": ["Last-Event-ID"] },
                { "method": "GET", "path": "/api/v2/assets/:kb/<path>", "auth": "bearer_or_cookie" },
                { "method": "POST", "path": "/api/v2/assets/:kb/<path>", "auth": "bearer_or_cookie" },
                { "method": "POST", "path": "/mcp", "auth": "bearer_or_cookie" }
            ],
            "inspector_endpoint": "/",
            "sse_kb_filter": "?kb=<name>",
            "sse_replay_header": "Last-Event-ID",
            "assets_endpoint": "/api/v2/assets/:kb/<path>",
            "schema_endpoint": "/api/v2/schema.json",
            "mcp_endpoint": "/mcp",
            "rpc_ops": build_rpc_ops_discovery()
        }),
        None,
        validated_origin,
    );
}

pub(crate) fn handle_api_schema(stream: &mut HttpStream, validated_origin: Option<&str>) {
    let body = fes2_model::json_schema::api_v2_json_schema_str();
    write_raw_response(
        stream,
        200,
        "OK",
        "application/schema+json",
        body.as_bytes(),
        validated_origin,
    );
}

pub(crate) fn build_rpc_ops_discovery() -> Value {
    const HINTS_JSON: &str = r#"{
        "orient": { "params": { "kb": "optional", "profile": "optional", "id": "optional", "budget_words": "optional", "claim_worker": "optional", "claim_ttl_secs": "optional (default: kb default_ttl_secs or 1800)", "claim_durable": false, "cold_copy": false, "strip_sections": [], "from_index": false } },
        "query": { "params": { "text": "optional", "mode": "lexical|semantic|hybrid", "rerank": false, "min_score": "optional (-1.0..=1.0, default 0.38)", "entry_type": "optional", "exclude_types": [], "exclude_tags": [], "exclude_kbs": [], "where_clauses": "optional (WhereClause {target, op, value} | expr)", "has_meta": false, "meta_kinds": [], "with_meta_fields": false, "sort": "optional", "group_by": "optional", "limit": 25 } },
        "get": { "params": { "id": "required", "kb": "optional", "max_body_lines": "optional", "include_fields": true, "with_meta_fields": false, "from_index": false, "outline": false, "include": [], "fields": [] } },
        "get_many": { "params": [{ "id": "required", "kb": "optional", "max_body_lines": "optional", "include_fields": true, "with_meta_fields": false, "from_index": false, "outline": false, "include": [], "fields": [] }] },
        "section": { "params": { "id": "required", "kb": "optional", "heading": "optional", "block": "optional" } },
        "create": { "params": { "title": "required", "entry_type": "note", "kb": "optional", "tags": [], "fields": {}, "body": "", "dry_run": false } },
        "patch": { "params": { "id": "required", "ops": "required[]", "expect_hash": "optional (required for replace_body/replace_section unless expect_body_hash)", "expect_body_hash": "optional", "expect_frontmatter_hash": "optional", "reason": "optional", "dry_run": false } },
        "move": { "params": { "id": "required", "new_rel_path": "required", "kb": "optional", "expect_hash": "required", "dry_run": false } },
        "delete": { "params": { "id": "required", "kb": "optional", "expect_hash": "required", "dry_run": false, "purge_meta": false } },
        "meta_append": { "params": { "id": "required", "kind": "required", "note": "required", "target": "entry", "supersedes": "optional" } },
        "meta_resolve": { "params": { "id": "required", "challenge_id": "required", "note": "required", "kb": "optional", "author": "optional" } },
        "meta_list": { "params": { "id": "required", "kind": "optional", "kb": "optional", "stale_only": false } },
        "claims": { "params": { "id": "required", "kb": "optional", "outcome": "optional", "read": "optional", "claim_type": "optional" } },
        "changes": { "params": { "since": "optional", "kb": "optional", "limit": "optional", "git": "optional" } },
        "meta_stale_diff": { "params": { "id": "required", "kb": "optional", "record_id": "optional" } },
        "meta_ingest_proviso": { "params": { "id": "required", "mode": "verify|sweep", "payload": "required", "kb": "optional", "target": "optional", "source_tier": "optional", "note": "optional" } },
        "meta_inline": { "params": { "kb": "optional", "id": "optional", "dry_run": false } },
        "neighbors": { "params": { "id": "required", "kb": "optional", "depth": "optional", "direction": "out|in|both", "relations": [], "limit": "optional" } },
        "schema": { "params": { "kb": "optional" } },
        "lint": { "params": { "kb": "optional", "rules": [], "min_severity": "optional", "limit": "optional", "permissive": false, "summary": false, "ungrouped": false } },
        "queue_board": { "params": { "kb": "optional" } },
        "queue_ready": { "params": { "kb": "optional", "exclude_prefixes": [], "leaf_only": false, "limit": 25 } },
        "queue_check_ready": { "params": { "id": "required", "kb": "optional" } },
        "queue_review_queue": { "params": { "kb": "optional", "limit": 25 } },
        "queue_oldest": { "params": { "kb": "optional", "limit": 25 } },
        "queue_retest_due": { "params": { "kb": "optional", "undated": false, "limit": 25 } },
        "queue_asks": { "params": { "kb": "optional", "for": "optional", "kind": "optional", "limit": 25 } },
        "queue_pull_next": { "params": { "kb": "optional", "worker_id": "optional", "run_id": "optional", "ttl_secs": "optional (default: kb default_ttl_secs or 1800)", "durable": false, "exclude_prefixes": [], "leaf_only": false } },
        "queue_claim": { "params": { "id": "required", "worker_id": "required", "ttl_secs": "optional (default: kb default_ttl_secs or 1800)", "durable": false } },
        "queue_heartbeat": { "params": { "id": "required", "worker_id": "required", "ttl_secs": "optional (default: kb default_ttl_secs or 1800)" } },
        "queue_release": { "params": { "id": "required", "worker_id": "optional", "force": false } },
        "queue_submit": { "params": { "id": "required", "worker_id": "optional", "note": "optional", "expect_hash": "optional", "force": false } },
        "queue_review": { "params": { "id": "required", "verdict": "approved|changes_requested", "reviewer": "optional", "reason": "optional", "expect_hash": "optional" } },
        "queue_park": { "params": { "id": "required", "worker_id": "optional", "awaiting": "required", "retest_after": "optional", "expect_hash": "optional", "force": false } },
        "queue_unpark": { "params": { "id": "required", "kb": "optional", "worker_id": "optional", "expect_hash": "optional", "dry_run": false, "force": false, "answer": "optional", "author": "optional" } },
        "queue_absorb": { "params": { "id": "required", "note": "required", "worker_id": "optional" } },
        "queue_transition": { "params": { "id": "required", "to_status": "required", "worker_id": "optional", "reason": "optional", "release_lease": true, "force": false } },
        "queue_pulse": { "params": { "kb": "optional", "since": "optional", "limit": 25 } },
        "commit": { "params": { "ids": "required[]", "message": "required", "dry_run": false } },
        "artifact_attach": { "params": { "kb": "optional", "archive_root": "optional", "source_hash": "optional", "source_ref": "optional" } },
        "artifact_attach_layer": { "params": { "kb": "optional", "source_hash": "required", "layer_kind": "required", "content": "optional", "archive_root": "optional", "layer_hash": "optional", "supersedes_layer_hash": "optional" } },
        "artifact_ingest_proviso": { "params": { "kb": "optional", "payload": "required", "archive_root": "optional", "supersedes_layer_hash": "optional" } },
        "artifact_verify": { "params": { "kb": "optional" } },
        "artifact_slice": { "params": { "kb": "optional", "hash": "required", "layer_hash": "optional", "locator": "required (line:N|lines:N-M)" } },
        "sync": { "params": { "kb": "optional", "embed": false } },
        "health": { "params": {} }
    }"#;
    let mut hints: serde_json::Map<String, Value> =
        serde_json::from_str(HINTS_JSON).unwrap_or_default();
    let mut out = serde_json::Map::new();
    for &op in Request::http_rpc_op_names() {
        let desc = hints.remove(op).unwrap_or_else(|| json!({ "params": {} }));
        out.insert(op.to_owned(), desc);
    }
    Value::Object(out)
}
