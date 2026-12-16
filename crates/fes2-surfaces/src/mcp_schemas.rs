use serde_json::{json, Value};

fn tool_def(
    name: &str,
    description: &str,
    schema: Value,
    read_only: bool,
    destructive: bool,
) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": destructive,
            "idempotentHint": read_only,
            "openWorldHint": false
        }
    })
}

pub fn tool_definitions() -> Vec<Value> {
    let mut tools = read_query_tools();
    tools.extend(read_graph_tools());
    tools.extend(write_entry_tools());
    tools.extend(write_coord_tools());
    tools
}

fn read_query_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_orient",
            "Inspect KB schemas, types, relations, epistemic counts, role-profiled item context, or atomically claim a focal item.",
            json!({
                "type": "object",
                "properties": {
                    "kb": { "type": "string" },
                    "profile": { "type": "string" },
                    "id": { "type": "string" },
                    "budget_words": { "type": "integer", "minimum": 1 },
                    "claim_worker": { "type": "string" },
                    "claim_ttl_secs": { "type": "integer", "minimum": 1 }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_query",
            "Search and filter KB entries with FTS5 ranking, structured where clauses, epistemic filters, and facets.",
            json!({
                "type": "object",
                "properties": {
                    "kbs": { "type": "array", "items": { "type": "string" } },
                    "text": { "type": "string" },
                    "entry_type": { "type": "string" },
                    "tag": { "type": "string" },
                    "where": { "type": "array", "items": { "type": "string" } },
                    "epistemic": { "type": "string", "enum": ["verified", "supported", "unverified", "stale", "contested", "refuted", "compromised"] },
                    "group_by": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1 },
                    "offset": { "type": "integer", "minimum": 0 }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_get",
            "Read one or more KB entries by id (or kb:id handle) with content_hash, spans, and epistemic status.",
            json!({
                "type": "object",
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "ids": { "type": "array", "items": { "type": "string" } },
                    "max_body_lines": { "type": "integer", "minimum": 1 }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
    ]
}

fn read_graph_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_section",
            "Read a specific heading subtree or ^block-id span with its value_hash for verification anchoring.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "heading": { "type": "string" },
                    "block": { "type": "string" }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_neighbors",
            "List outgoing and incoming graph links with inverse relations and neighbor epistemic states.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_meta_list",
            "List companion .kb/meta/ records and live verification freshness for an entry.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "kind": { "type": "string" }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_lint",
            "Validate schema conformance, paths, links, status/epistemic gates, and staleness.",
            json!({
                "type": "object",
                "properties": {
                    "kb": { "type": "string" }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "queue_inspect",
            "Inspect multi-agent queue lanes ('board'), unleased/unblocked dispatch items ('ready'), or watcher pulse ('pulse').",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["board", "ready", "pulse"] },
                    "kb": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1 },
                    "since": { "type": "string" }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
    ]
}

fn write_entry_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_create",
            "Create a schema-validated Markdown entry on disk.",
            json!({
                "type": "object",
                "required": ["title"],
                "properties": {
                    "kb": { "type": "string" },
                    "entry_type": { "type": "string" },
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "summary": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "fields": { "type": "object" },
                    "body": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_patch",
            "Surgically patch frontmatter fields, headings, or ^blocks without reformatting untouched bytes (supports expect_hash CAS).",
            json!({
                "type": "object",
                "required": ["id", "ops"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "expect_hash": { "type": "string" },
                    "reason": { "type": "string" },
                    "ops": { "type": "array", "items": { "type": "object" } },
                    "dry_run": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_move",
            "Move an entry to a new relative .md path inside its KB.",
            json!({
                "type": "object",
                "required": ["id", "new_rel_path"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "new_rel_path": { "type": "string" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_delete",
            "Delete an entry and its companion .kb/meta/ ledger (supports expect_hash CAS and dry_run).",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "expect_hash": { "type": "string" },
                    "dry_run": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            false,
            true,
        ),
    ]
}

fn write_coord_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_meta_append",
            "Append an epistemic meta record (verification, sweep, challenge, work_log, review, comment) or resolve an open challenge.",
            json!({
                "type": "object",
                "required": ["id", "note"],
                "properties": {
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "kind": { "type": "string" },
                    "author": { "type": "string" },
                    "target": { "type": "string" },
                    "quote": { "type": "string" },
                    "source_ref": { "type": "string" },
                    "scope": { "type": "string" },
                    "verdict": { "type": "string" },
                    "resolved": { "type": "boolean" },
                    "challenge_id": { "type": "string" },
                    "data": { "type": "object" },
                    "note": { "type": "string" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "queue_act",
            "Act on the multi-agent queue via WAL leases ('claim', 'heartbeat', 'release') or validated state transitions ('transition').",
            json!({
                "type": "object",
                "required": ["action", "id"],
                "properties": {
                    "action": { "type": "string", "enum": ["claim", "heartbeat", "release", "transition"] },
                    "kb": { "type": "string" },
                    "id": { "type": "string" },
                    "worker_id": { "type": "string" },
                    "run_id": { "type": "string" },
                    "ttl_secs": { "type": "integer", "minimum": 1 },
                    "to_status": { "type": "string" },
                    "reason": { "type": "string" },
                    "expect_hash": { "type": "string" },
                    "release_lease": { "type": "boolean" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_feedback",
            "Record an agent or human tool usability friction report (ADR-0005).",
            json!({
                "type": "object",
                "required": ["slug", "friction"],
                "properties": {
                    "slug": { "type": "string" },
                    "persona": { "type": "string" },
                    "context": { "type": "string" },
                    "friction": { "type": "string" },
                    "worked_well": { "type": "string" },
                    "dir": { "type": "string" }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
    ]
}
