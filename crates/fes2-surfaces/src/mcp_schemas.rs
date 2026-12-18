use crate::mcp_write_schemas::{write_coord_tools, write_entry_tools};
use fes2_model::param_bounds::{
    MAX_BUDGET_WORDS, MAX_LEASE_TTL_SECS, MAX_LINT_LIMIT, MAX_MAX_BODY_LINES, MAX_NEIGHBOR_DEPTH,
    MAX_QUERY_LIMIT, MAX_QUERY_OFFSET, MIN_BUDGET_WORDS, MIN_LEASE_TTL_SECS, MIN_LINT_LIMIT,
    MIN_MAX_BODY_LINES, MIN_NEIGHBOR_DEPTH, MIN_QUERY_LIMIT, VALID_EPISTEMIC_STATES,
    VALID_LINT_SEVERITIES, VALID_NEIGHBOR_DIRECTIONS, VALID_QUEUE_INSPECT_ACTIONS,
    VALID_SEARCH_MODES,
};
use fes2_model::MetaKind;
use serde_json::{json, Value};

pub(crate) fn tool_def(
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
            "Inspect KB schemas (pass schema_only=true or entry_type for full SchemaOutcome including orient_profile_details), types, relations, epistemic counts, or role-profiled item context; strictly read-only unless claim_worker is passed to atomically acquire a WAL lease.",
            json!({
                "type": "object",
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name filter or disambiguator." },
                    "schema_only": { "type": "boolean", "description": "Return full schema details (types, fields, state machines, protocols, and orient_profile_details) instead of an orient brief (read-only)." },
                    "entry_type": { "type": "string", "description": "Filter schema inspection to one declared entry type or alias (implies schema_only=true; read-only)." },
                    "profile": { "type": "string", "description": "Declared orient_profile name from kb.yaml (e.g. 'dev', 'reviewer')." },
                    "id": { "type": "string", "description": "Focal entry ID or 'kb:id' handle to orient around." },
                    "budget_words": { "type": "integer", "minimum": MIN_BUDGET_WORDS, "maximum": MAX_BUDGET_WORDS, "description": "Override word budget cap from the orient profile." },
                    "claim_worker": { "type": "string", "description": "Atomically acquire a WAL TTL lease on the focal entry for this worker ID (only mutating parameter on kb_orient)." },
                    "claim_ttl_secs": { "type": "integer", "minimum": MIN_LEASE_TTL_SECS, "maximum": MAX_LEASE_TTL_SECS, "description": "Lease TTL in seconds when 'claim_worker' is passed (defaults to kb.yaml default_ttl_secs or 1800)." },
                    "claim_durable": { "type": "boolean", "description": "Persist the 'claim_worker' claim durably on disk (status/assignee + .kb/meta/) so it survives cache rebuilds." },
                    "cold_copy": { "type": "boolean", "description": "Blind-review prose mode: strips frontmatter (except subtitle), meta_tail, linked sections, HTML comments, and default internal headings (Work Log, Revision Log, Fact-Check Log, Open Items); defaults to uncapped prose unless budget_words is set, and redacts internal identifiers." },
                    "strip_sections": { "type": "array", "items": { "type": "string" }, "description": "Additional Markdown heading titles to strip under cold_copy (e.g. ['Sources'])." },
                    "from_index": { "type": "boolean", "description": "Allow reading indexed KB summaries, focal metadata, and body from SQLite cache when source KB folders are unreadable." }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        kb_query_tool(),
        tool_def(
            "kb_get",
            "Read one or more KB entries by id (or kb:id handle) with content_hash, spans, and epistemic status.",
            json!({
                "type": "object",
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id'/'ids' are unqualified." },
                    "id": { "type": "string", "description": "Single entry ID or 'kb:id' handle (mutually exclusive with 'ids')." },
                    "ids": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "Non-empty batch of entry IDs or 'kb:id' handles." },
                    "max_body_lines": { "type": "integer", "minimum": MIN_MAX_BODY_LINES, "maximum": MAX_MAX_BODY_LINES, "description": "Truncate Markdown body to N lines (sets body_truncated=true)." },
                    "include_fields": { "type": "boolean", "description": "Include frontmatter 'fields' map in projection (defaults to true; set false for body-only)." },
                    "with_meta_fields": { "type": "boolean", "description": "Rebuild declared 'meta_fields' from .kb/meta/ under a separate 'meta_fields' key (never mixed into 'fields')." },
                    "from_index": { "type": "boolean", "description": "Read indexed entry metadata, body, and epistemic status from SQLite cache when the source KB folder is unreadable." },
                    "outline": { "type": "boolean", "description": "Return heading hierarchy, line spans, and ^block-id anchors in 'outline' while omitting full 'body' text (defaults to false)." },
                    "include": { "type": "array", "items": { "type": "string" }, "description": "Opt-in detail fields or meta records to include (e.g. ['claims', 'meta'], ['all'], or a detail:true field name)." },
                    "fields": { "type": "array", "items": { "type": "string" }, "description": "Specific frontmatter field names to project onto the entry (conflicts with include_fields=false)." }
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
        "Search and filter KB entries with FTS5 lexical, semantic vector, or hybrid RRF ranking, optional reranking, structured where clauses, epistemic filters, sorting, and facets.",
        json!({
            "type": "object",
            "properties": {
                "kb": { "type": "string", "description": "Restrict search to a single knowledge base name (merges with 'kbs')." },
                "kbs": { "type": "array", "items": { "type": "string" }, "description": "Restrict search to specific knowledge base names." },
                "exclude_kbs": { "type": "array", "items": { "type": "string" }, "description": "Exclude specific knowledge base names from search." },
                "text": { "type": "string", "description": "Search query text (omit for pure structured/epistemic filtering)." },
                "mode": { "type": "string", "enum": VALID_SEARCH_MODES, "description": "Retrieval mode: 'lexical' (FTS5 BM25, default), 'semantic' (vector cosine), or 'hybrid' (RRF fusion of lexical and semantic)." },
                "rerank": { "type": "boolean", "description": "Rescore top candidates with the cross-encoder reranker (defaults to false)." },
                "entry_type": { "type": "string", "description": "Filter by a single entry type declared in kb.yaml." },
                "entry_types": { "type": "array", "items": { "type": "string" }, "description": "Filter by multiple entry types declared in kb.yaml (OR-matched)." },
                "exclude_types": { "type": "array", "items": { "type": "string" }, "description": "Exclude specific entry types (expanded through schema aliases)." },
                "tag": { "type": "string", "description": "Filter by a single tag." },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "Filter by multiple tags." },
                "exclude_tags": { "type": "array", "items": { "type": "string" }, "description": "Exclude entries carrying any of these tags." },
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
                                    "op": { "type": "string", "enum": ["eq", "ne", "lt", "lte", "gt", "gte", "in", "within", "overlaps", "=", "!=", "<", "<=", ">", ">="] },
                                    "value": { "type": "string" }
                                },
                                "additionalProperties": false
                            }
                        ]
                    },
                    "description": "Structured frontmatter, dotted protocol, or graph traversal predicates (e.g., 'quantifiable.value>=1000', 'temporal.overlaps=2025', 'locatable.within=lat,lon,50km', 'FIELD IN \"a, b\",\"c\"', 'graph.descendants_of(parent_org)=kb:id', 'graph.ancestors_of(rel)=kb:id', 'graph.downstream_of(rel)=kb:id', 'graph.upstream_of(rel)=kb:id', 'graph.reachable(rel)=kb:id' [excludes wikilink unless named], 'graph.cycles(rel)=true', 'graph.max_depth=16', 'graph.via.temporal.overlaps=2025', 'graph.via.verifiable.state=fresh', or {target, op, value} objects)."
                },
                "epistemic": {
                    "type": "string",
                    "enum": VALID_EPISTEMIC_STATES,
                    "description": "Filter by computed truth-functional epistemic state."
                },
                "has_meta": {
                    "type": "boolean",
                    "description": "Filter to entries having at least one companion .kb/meta/ record."
                },
                "meta_kind": {
                    "type": "string",
                    "enum": MetaKind::ALL_NAMES,
                    "description": "Filter to entries having at least one .kb/meta/ record of this kind (also accepts kebab-case like 'pass-log')."
                },
                "meta_kinds": {
                    "type": "array",
                    "items": {
                        "type": "string",
                        "enum": MetaKind::ALL_NAMES
                    },
                    "description": "Filter to entries having at least one .kb/meta/ record of any listed kind."
                },
                "group_by": { "type": "string", "description": "Aggregate facet counts by field name, dotted protocol column ('locatable.address', 'quantifiable.unit', 'verifiable.state'), 'type', 'kb', or 'epistemic'." },
                "sort": { "type": "string", "description": "Sort hits: 'score', 'date[:asc|:desc]', 'mtime[:asc|:desc]', 'updated[:asc|:desc]', 'importance[:asc|:desc]', 'title[:asc|:desc]', 'id[:asc|:desc]', or projected protocol column ('-quantifiable.value', 'temporal.start:asc', 'locatable.distance')." },
                "since": { "type": "string", "description": "Include entries on or after this ISO date, RFC3339 timestamp, or relative duration ('15m', '1h', '7d'); sub-day windows match RFC3339 timestamps/mtime rather than date-only YYYY-MM-DD." },
                "until": { "type": "string", "description": "Include entries on or before this ISO date, RFC3339 timestamp, or relative duration ('15m', '1h', '7d')." },
                "include_fields": { "type": "boolean", "description": "Include frontmatter 'fields' map on each hit (defaults to false for compact results)." },
                "with_meta_fields": { "type": "boolean", "description": "Rebuild declared 'meta_fields' from .kb/meta/ onto each hit under 'meta_fields'." },
                "fields": { "type": "array", "items": { "type": "string" }, "description": "Specific frontmatter field names to project onto each hit." },
                "facets_only": { "type": "boolean", "description": "Return facet counts without listing hit rows (useful with group_by)." },
                "limit": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_LIMIT, "description": "Maximum hits to return (>= 1, or 0 when group_by or facets_only is set; defaults to 25)." },
                "offset": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_OFFSET, "description": "Pagination offset into matched results (defaults to 0)." }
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
            "Read a specific heading subtree or ^block-id span with its value_hash for verification anchoring.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Entry ID or 'kb:id' handle." },
                    "heading": { "type": "string", "description": "Markdown heading title, slug, or '#heading' selector to extract." },
                    "block": { "type": "string", "description": "Trailing '^block-id' anchor to extract." }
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
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Focal entry ID or 'kb:id' handle." },
                    "depth": { "type": "integer", "minimum": MIN_NEIGHBOR_DEPTH, "maximum": MAX_NEIGHBOR_DEPTH, "description": "Traversal hop depth (must be 1..=10; defaults to 1)." },
                    "direction": { "type": "string", "enum": VALID_NEIGHBOR_DIRECTIONS, "description": "Edge direction filter ('out', 'in', or 'both')." },
                    "relations": { "type": "array", "items": { "type": "string" }, "description": "Restrict traversal to specific relation names." },
                    "limit": { "type": "integer", "minimum": MIN_QUERY_LIMIT, "maximum": MAX_QUERY_LIMIT, "description": "Maximum neighbor edges to return (must be >= 1)." }
                },
                "additionalProperties": false
            }),
            true,
            false,
        ),
        tool_def(
            "kb_meta_list",
            "List companion .kb/meta/ records and live verification freshness for an entry, filter to stale records (stale_only=true), compute prior-vs-current stale verification diffs (stale_diff=true), or inspect joined entry claims via view='claims'.",
            json!({
                "type": "object",
                "required": ["id"],
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Entry ID or 'kb:id' handle." },
                    "view": {
                        "type": "string",
                        "enum": crate::mcp_read_builders::VALID_META_LIST_VIEWS,
                        "description": "View to return: 'meta' (default; .kb/meta/ records) or 'claims' (entry claims joined with active .kb/meta/ verification state)."
                    },
                    "kind": {
                        "type": "string",
                        "enum": MetaKind::ALL_NAMES,
                        "description": "Optional filter by meta record kind (valid when view='meta'; cannot be combined with stale_diff=true)."
                    },
                    "stale_only": {
                        "type": "boolean",
                        "description": "Filter returned meta records to stale verifications only (valid when view='meta'; defaults to false; cannot be combined with stale_diff=true)."
                    },
                    "stale_diff": {
                        "type": "boolean",
                        "description": "Compute structured prior-vs-current anchor diffs for stale verifications instead of listing raw records (valid when view='meta'; defaults to false)."
                    },
                    "record_id": {
                        "type": "string",
                        "description": "For stale_diff=true: restrict stale anchor diff output to one specific verification record ID ('m-...')."
                    },
                    "claim_outcome": { "type": "string", "description": "For view='claims': filter claims by verification outcome (e.g. 'verified', 'supported', 'stale', 'unverified')." },
                    "claim_read": { "type": "string", "description": "For view='claims': filter claims by read status (e.g. 'fetched', 'unread')." },
                    "claim_type": { "type": "string", "description": "For view='claims': filter claims by claim type." }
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
                    "kb": { "type": "string", "description": "Optional knowledge base name to scope lint checks." },
                    "rules": { "type": "array", "items": { "type": "string" }, "description": "Optional list of specific lint rule IDs to run." },
                    "min_severity": { "type": "string", "enum": VALID_LINT_SEVERITIES, "description": "Minimum finding severity ('error' or 'warning')." },
                    "limit": { "type": "integer", "minimum": MIN_LINT_LIMIT, "maximum": MAX_LINT_LIMIT, "description": "Maximum lint findings to return (must be >= 1)." },
                    "permissive": { "type": "boolean", "description": "Treat schema warnings/soft violations permissively when supported." },
                    "summary": { "type": "boolean", "description": "Emphasize per-KB rollup summary including broken-link classification totals." }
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
        "Inspect multi-agent queue lanes ('board'), dispatchable items ('ready'), readiness diagnostics ('check_ready'), review queue ('review_queue'), age-ordered items ('oldest'), due retests ('retest_due'), typed asks ('asks'), or watcher pulse ('pulse').",
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": VALID_QUEUE_INSPECT_ACTIONS,
                    "description": "Queue view: 'board', 'ready', 'pulse', 'check_ready' (requires id), 'review_queue', 'oldest', 'retest_due', or 'asks'."
                },
                "kb": { "type": "string", "description": "Optional knowledge base name filter." },
                "id": { "type": "string", "description": "Entry ID or 'kb:id' handle (required for 'check_ready')." },
                "limit": { "type": "integer", "minimum": 0, "maximum": MAX_QUERY_LIMIT, "description": "Maximum items/events to return (0 = unlimited across queue_inspect actions)." },
                "lane": { "type": "string", "description": "For 'board': filter to a single lane name (case-insensitive)." },
                "summary": { "type": "boolean", "description": "For 'board': return lane counts only without individual item rows." },
                "include_settled": { "type": "boolean", "description": "For 'board': include settled lanes/items (excluded by default)." },
                "since": { "type": "string", "description": "ISO date (YYYY-MM-DD), RFC3339 timestamp, or relative duration (e.g. 15m, 1h, 7d) filter for 'pulse' recent_meta events." },
                "undated": { "type": "boolean", "description": "For 'retest_due': return items parked with 'parked_awaiting' and no 'retest_after' date." },
                "include_future_retest": { "type": "boolean", "description": "For 'ready': include open items whose 'retest_after' date is strictly in the future." },
                "exclude_prefixes": { "type": "array", "items": { "type": "string" }, "description": "For 'ready': exclude entries whose ID starts with any of these prefixes (case-insensitive)." },
                "leaf_only": { "type": "boolean", "description": "For 'ready': exclude container items (referenced via subtask_of/parent, epic-* IDs, or kind=epic/milestone)." },
                "entry_type": { "type": "string", "description": "For 'ready': filter by a single entry type declared in kb.yaml." },
                "entry_types": { "type": "array", "items": { "type": "string" }, "description": "For 'ready': filter by multiple entry types declared in kb.yaml (OR-matched)." },
                "tag": { "type": "string", "description": "For 'ready': filter by a single tag." },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "For 'ready': filter by multiple tags." },
                "where": { "type": "array", "items": { "type": "string" }, "description": "For 'ready': frontmatter/protocol filter expressions matching kb_query syntax." },
                "for": { "type": "string", "description": "For 'asks': filter by 'ask.for' (or 'parked_awaiting' / 'assignee') actor name." },
                "kind": { "type": "string", "description": "For 'asks': filter by 'ask.kind'." }
            },
            "additionalProperties": false
        }),
        true,
        false,
    )
}
