//! MCP tool catalog. `tool_definitions()` is the advertised (diet) `tools/list`
//! payload; `validation_definitions()` additionally carries the hidden
//! backward-compatible alias properties (e.g. singular `tag` next to `tags`)
//! that argument validation still accepts.

use crate::mcp_write_schemas::{write_coord_tools, write_entry_tools};
use fes2_model::param_bounds::{
    MAX_BUDGET_WORDS, MAX_LINT_LIMIT, MAX_MAX_BODY_LINES, MAX_NEIGHBOR_DEPTH, MAX_QUERY_LIMIT,
    MAX_QUERY_OFFSET, MIN_BUDGET_WORDS, MIN_LINT_LIMIT, MIN_MAX_BODY_LINES, MIN_NEIGHBOR_DEPTH,
    MIN_QUERY_LIMIT, VALID_EPISTEMIC_STATES, VALID_LINT_SEVERITIES, VALID_NEIGHBOR_DIRECTIONS,
    VALID_QUEUE_INSPECT_ACTIONS, VALID_SEARCH_MODES,
};
use fes2_model::MetaKind;
use serde_json::{json, Value};

/// Marker key on a property schema that is accepted by validation but never advertised.
const ALIAS_MARKER: &str = "x-alias";

pub(crate) fn tool_def(
    name: &str,
    description: &str,
    schema: Value,
    read_only: bool,
    destructive: bool,
) -> Value {
    let mut annotations = json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "openWorldHint": false
    });
    if read_only {
        // Read tools are idempotent; the MCP default for `idempotentHint` is already false.
        annotations["idempotentHint"] = Value::Bool(true);
    }
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": annotations
    })
}

pub(crate) fn str_prop(desc: &str) -> Value {
    json!({ "type": "string", "description": desc })
}

pub(crate) fn bool_prop(desc: &str) -> Value {
    json!({ "type": "boolean", "description": desc })
}

pub(crate) fn list_prop(desc: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": desc })
}

/// Tags a property as a hidden compatibility alias of a sibling property.
pub(crate) fn alias(mut prop: Value) -> Value {
    prop[ALIAS_MARKER] = Value::Bool(true);
    prop
}

pub(crate) fn is_alias(prop: &Value) -> bool {
    prop.get(ALIAS_MARKER).and_then(Value::as_bool) == Some(true)
}

/// Full catalog including hidden alias properties; used for argument validation.
pub(crate) fn validation_definitions() -> Vec<Value> {
    let mut tools = read_query_tools();
    tools.extend(read_graph_tools());
    tools.extend(write_entry_tools());
    tools.extend(write_coord_tools());
    tools
}

/// Advertised catalog for `tools/list`: hidden aliases and markers stripped.
pub fn tool_definitions() -> Vec<Value> {
    let mut tools = validation_definitions();
    for tool in &mut tools {
        if let Some(props) = tool
            .pointer_mut("/inputSchema/properties")
            .and_then(Value::as_object_mut)
        {
            props.retain(|_, p| !is_alias(p));
        }
    }
    tools
}

/// Advertised catalog for `fes mcp --read-only`: only tools with `readOnlyHint: true`.
pub fn read_only_tool_definitions() -> Vec<Value> {
    tool_definitions()
        .into_iter()
        .filter(|tool| {
            tool.pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool)
                == Some(true)
        })
        .collect()
}

pub fn is_read_only_mcp_tool(name: &str) -> bool {
    validation_definitions().into_iter().any(|tool| {
        tool.get("name").and_then(Value::as_str) == Some(name)
            && tool
                .pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool)
                == Some(true)
    })
}

pub fn is_known_mcp_tool(name: &str) -> bool {
    validation_definitions()
        .into_iter()
        .any(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
}

fn read_query_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_orient",
            "Read-only KB orientation: schema, epistemic counts, role-profiled focal context. Never writes; claim via queue_act.",
            json!({
                "type": "object",
                "properties": {
                    "kb": str_prop("KB name filter."),
                    "schema_only": bool_prop("Full schema instead of a brief."),
                    "entry_type": str_prop("One type's schema (implies schema_only)."),
                    "profile": str_prop("kb.yaml orient profile."),
                    "id": str_prop("Focal entry ID or 'kb:id'."),
                    "budget_words": { "type": "integer", "minimum": MIN_BUDGET_WORDS, "maximum": MAX_BUDGET_WORDS, "description": "Word budget override." },
                    "cold_copy": bool_prop("Blind-review prose; strips metadata, redacts IDs."),
                    "strip_sections": list_prop("cold_copy: extra headings to strip."),
                    "from_index": bool_prop("Read from SQLite cache if KB unreadable.")
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        kb_query_tool(),
        tool_def(
            "kb_get",
            "Read entries with content_hash (CAS token), spans, epistemic status.",
            json!({
                "type": "object",
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": alias(str_prop("Single entry ID or 'kb:id' (alias of one-element 'ids').")),
                    "ids": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "Entry IDs or 'kb:id'." },
                    "max_body_lines": { "type": "integer", "minimum": MIN_MAX_BODY_LINES, "maximum": MAX_MAX_BODY_LINES, "description": "Truncate body to N lines (voids write hash)." },
                    "include_fields": bool_prop("Include 'fields' (default true)."),
                    "with_meta_fields": bool_prop("Add 'meta_fields' from .kb/meta/."),
                    "from_index": bool_prop("Read from SQLite cache if KB unreadable."),
                    "outline": bool_prop("Heading/^block outline instead of body."),
                    "include": list_prop("Extras: 'claims', 'meta', 'all' or a detail field."),
                    "fields": list_prop("Frontmatter fields to project.")
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
    ]
}

fn kb_query_tool() -> Value {
    tool_def(
        "kb_query",
        "Search/filter entries: lexical, semantic or hybrid; predicates, epistemic filters, facets.",
        json!({
            "type": "object",
            "properties": {
                "kb": str_prop("Restrict to one KB."),
                "kbs": alias(list_prop("Restrict to these KBs.")),
                "exclude_kbs": list_prop("Exclude these KBs."),
                "text": str_prop("Query text (omit to filter only)."),
                "mode": { "type": "string", "enum": VALID_SEARCH_MODES, "description": "'lexical' (default), 'semantic' or 'hybrid'." },
                "rerank": bool_prop("Cross-encoder rerank."),
                "min_score": { "type": "number", "minimum": -1.0, "maximum": 1.0, "description": "Cosine cutoff for semantic/hybrid (default 0.38)." },
                "entry_type": alias(str_prop("Single entry type.")),
                "entry_types": list_prop("Entry types (OR-matched)."),
                "exclude_types": list_prop("Entry types to exclude."),
                "tag": alias(str_prop("Single tag.")),
                "tags": list_prop("Tags to filter by."),
                "exclude_tags": list_prop("Tags to exclude."),
                "where": {
                    "type": "array",
                    "items": {
                        "oneOf": [
                            { "type": "string" },
                            {
                                "type": "object",
                                "required": ["target", "op", "value"],
                                "properties": {
                                    "target": { "type": "string" },
                                    "op": { "type": "string", "enum": ["eq", "ne", "lt", "lte", "gt", "gte", "in", "within", "overlaps"] },
                                    "value": { "type": "string" }
                                }
                            }
                        ]
                    },
                    "description": "Predicates: 'field>=1000', 'temporal.overlaps=2025', 'locatable.within=lat,lon,50km', 'graph.descendants_of(rel)=kb:id' (also ancestors_of|downstream_of|upstream_of|reachable), or {target,op,value}."
                },
                "epistemic": { "type": "string", "enum": VALID_EPISTEMIC_STATES, "description": "Epistemic state." },
                "has_meta": bool_prop("Only entries with meta records."),
                "meta_kind": alias(json!({ "type": "string", "enum": MetaKind::ALL_NAMES, "description": "One meta kind." })),
                "meta_kinds": { "type": "array", "items": { "type": "string", "enum": MetaKind::ALL_NAMES }, "description": "Entries with a meta record of any kind." },
                "group_by": str_prop("Facet by field, 'type', 'kb', 'epistemic', or dotted protocol field (temporal.precision, locatable.country|region|address, quantifiable.unit|kind, synthesizing.spoke, verifiable.state|source_tier)."),
                "sort": str_prop("'score', date|mtime|updated|importance|title|id[:asc|:desc], or a protocol column."),
                "since": str_prop("On/after ISO date, RFC3339 or relative ('7d')."),
                "until": str_prop("On/before ISO date, RFC3339 or relative."),
                "include_fields": bool_prop("Include 'fields' per hit."),
                "with_meta_fields": bool_prop("Add 'meta_fields' per hit."),
                "fields": list_prop("Fields to project per hit."),
                "facets_only": bool_prop("Facet counts only."),
                "limit": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_LIMIT, "description": "Max hits (default 25; 0 with group_by/facets_only)." },
                "offset": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_OFFSET, "description": "Pagination offset (default 0)." }
            },
            "additionalProperties": false
        }),
        true,
        false,
    )
}

fn read_graph_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_section",
            "Read a heading subtree or ^block with value_hash.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Entry ID or 'kb:id'."),
                    "heading": str_prop("Heading title, slug or '#heading'."),
                    "block": str_prop("Trailing '^block-id' anchor.")
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_neighbors",
            "Incoming/outgoing links with neighbor epistemic states.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Focal entry ID or 'kb:id'."),
                    "depth": { "type": "integer", "minimum": MIN_NEIGHBOR_DEPTH, "maximum": MAX_NEIGHBOR_DEPTH, "description": "Hop depth (default 1)." },
                    "direction": { "type": "string", "enum": VALID_NEIGHBOR_DIRECTIONS, "description": "Edge direction." },
                    "relations": list_prop("Relation names to follow."),
                    "limit": { "type": "integer", "minimum": MIN_QUERY_LIMIT, "maximum": MAX_QUERY_LIMIT, "description": "Max edges." }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_meta_list",
            "List .kb/meta/ records with live freshness; stale_only/stale_diff for stale verifications; view='claims' for claims.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Entry ID or 'kb:id'."),
                    "view": { "type": "string", "enum": crate::mcp_read_builders::VALID_META_LIST_VIEWS, "description": "'meta' (default) or 'claims'." },
                    "kind": { "type": "string", "enum": MetaKind::ALL_NAMES, "description": "Meta kind filter." },
                    "stale_only": bool_prop("Stale verifications only."),
                    "stale_diff": bool_prop("Prior-vs-current anchor diffs of stale verifications."),
                    "record_id": str_prop("stale_diff: one record ('m-...')."),
                    "claim_outcome": str_prop("claims: outcome filter."),
                    "claim_read": str_prop("claims: read-status filter."),
                    "claim_type": str_prop("claims: type filter.")
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_lint",
            "Validate schema, links, gates, staleness.",
            json!({
                "type": "object",
                "properties": {
                    "kb": str_prop("KB name to scope lint."),
                    "rules": list_prop("Lint rule IDs to run."),
                    "min_severity": { "type": "string", "enum": VALID_LINT_SEVERITIES, "description": "Minimum severity." },
                    "limit": { "type": "integer", "minimum": MIN_LINT_LIMIT, "maximum": MAX_LINT_LIMIT, "description": "Max findings, errors first (default 50)." },
                    "permissive": bool_prop("Downgrade soft violations."),
                    "summary": bool_prop("Per-KB rollup."),
                    "ungrouped": bool_prop("One warning per entry, not per field.")
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        queue_inspect_tool(),
    ]
}

fn queue_inspect_tool() -> Value {
    tool_def(
        "queue_inspect",
        "Read-only queue views (see 'action').",
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": VALID_QUEUE_INSPECT_ACTIONS, "description": "View; check_ready needs id." },
                "kb": str_prop("KB name filter."),
                "id": str_prop("Entry ID or 'kb:id' (check_ready)."),
                "limit": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_LIMIT, "description": "Max items (0 = unlimited)." },
                "lane": str_prop("board: one lane (case-insensitive)."),
                "summary": bool_prop("board: lane counts only."),
                "include_settled": bool_prop("board: include settled lanes."),
                "since": str_prop("pulse: ISO date, RFC3339 or relative."),
                "undated": bool_prop("retest_due: parked without retest_after."),
                "include_future_retest": bool_prop("ready: include future retest_after."),
                "exclude_prefixes": list_prop("ready: skip IDs with these prefixes."),
                "leaf_only": bool_prop("ready: skip containers."),
                "entry_type": alias(str_prop("ready: single entry type.")),
                "entry_types": list_prop("ready: entry types (OR-matched)."),
                "tag": alias(str_prop("ready: single tag.")),
                "tags": list_prop("ready: tags to filter by."),
                "where": list_prop("ready: kb_query 'where' predicates."),
                "for": str_prop("asks: actor filter."),
                "kind": str_prop("asks: ask.kind filter.")
            },
            "additionalProperties": false
        }),
        true,
        false,
    )
}
