use crate::mcp_schemas::tool_def;
use fes2_model::param_bounds::{
    MAX_LEASE_TTL_SECS, MIN_LEASE_TTL_SECS, VALID_QUEUE_ACT_ACTIONS, VALID_SOURCE_TIERS,
};
use fes2_model::MetaKind;
use serde_json::{json, Value};

pub(crate) fn write_entry_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_create",
            "Create a schema-validated Markdown entry on disk.",
            json!({
                "type": "object",
                "required": ["title"],
                "properties": {
                    "kb": { "type": "string", "description": "Target knowledge base name (required only when library has multiple KBs)." },
                    "entry_type": { "type": "string", "description": "Entry type declared in kb.yaml (defaults to 'note')." },
                    "id": { "type": "string", "description": "Explicit entry ID slug (defaults to slugified title or id_template)." },
                    "title": { "type": "string", "description": "Human-readable entry title." },
                    "summary": { "type": "string", "description": "Optional one-line entry summary stored in frontmatter." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Tags to attach to the entry." },
                    "fields": { "type": "object", "description": "Domain frontmatter fields as key/value JSON pairs validated against kb.yaml." },
                    "body": { "type": "string", "description": "Markdown body prose (supports headings, [[wikilinks]], and trailing ^block-id anchors)." },
                    "dry_run": { "type": "boolean", "description": "Preview unified diff and validation without writing bytes to disk." }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_patch",
            "Surgically patch frontmatter fields, headings, ^blocks, or full Markdown body without reformatting untouched bytes (supports whole-file and disjoint-layer blake3 CAS).",
            json!({
                "type": "object",
                "required": ["id", "ops"],
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Entry ID or 'kb:id' handle to patch." },
                    "expect_hash": { "type": "string", "description": "Whole-file 'blake3:...' CAS guard hash from untruncated kb_get (or kb_orient when body_truncated is false); required for replace_body/replace_section unless expect_body_hash is given; refuses body writes on 'truncated:*' tokens with TRUNCATED_READ_WRITE_REFUSED and concurrent edits with CONFLICT." },
                    "expect_body_hash": { "type": "string", "description": "Body-only 'blake3:...' CAS guard hash; refuses write with CONFLICT if body changed while allowing concurrent frontmatter edits." },
                    "expect_frontmatter_hash": { "type": "string", "description": "Frontmatter-only 'blake3:...' CAS guard hash; refuses write with CONFLICT if frontmatter changed while allowing concurrent body edits." },
                    "reason": { "type": "string", "description": "Explanation required by guarded state_machine transitions." },
                    "ops": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Ordered list of surgical patch operations (`set`, `append`, `remove`, `unset`, `replace_section`, `append_section`, `replace_block`, `replace_body`).",
                        "items": patch_op_item_schema()
                    },
                    "dry_run": { "type": "boolean", "description": "Preview unified diff and simulated epistemic_state without writing to disk." }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_move",
            "Move an entry to a new relative .md path inside its KB (requires untruncated expect_hash CAS from kb_get without max_body_lines, or kb_orient when body_truncated is false).",
            json!({
                "type": "object",
                "required": ["id", "new_rel_path", "expect_hash"],
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Entry ID or 'kb:id' handle to move." },
                    "new_rel_path": { "type": "string", "description": "Destination relative '.md' path inside the KB root." },
                    "expect_hash": { "type": "string", "description": "Required untruncated whole-file 'blake3:...' CAS guard hash obtained from kb_get (without max_body_lines) or untruncated kb_orient." },
                    "dry_run": { "type": "boolean", "description": "Preview destination and checks without mutating disk." }
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_delete",
            "Delete an entry (requires untruncated expect_hash CAS from kb_get without max_body_lines, or kb_orient when body_truncated is false; retains companion .kb/meta/ ledger with a tombstone record by default; set purge_meta=true to delete the ledger).",
            json!({
                "type": "object",
                "required": ["id", "expect_hash"],
                "properties": {
                    "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                    "id": { "type": "string", "description": "Entry ID or 'kb:id' handle to delete." },
                    "expect_hash": { "type": "string", "description": "Required untruncated whole-file 'blake3:...' CAS guard hash obtained from kb_get (without max_body_lines) or untruncated kb_orient." },
                    "dry_run": { "type": "boolean", "description": "Preview deletion diff without removing files from disk." },
                    "purge_meta": { "type": "boolean", "description": "Permanently remove the companion .kb/meta/ ledger instead of retaining history (defaults to false)." }
                },
                "additionalProperties": false
            }),
            false,
            true,
        ),
    ]
}

fn patch_op_item_schema() -> Value {
    json!({
        "oneOf": [
            {
                "type": "object",
                "description": "Set a frontmatter field to a JSON value.",
                "required": ["op", "field", "value"],
                "properties": {
                    "op": { "type": "string", "const": "set", "description": "Operation name ('set')." },
                    "field": { "type": "string", "description": "Frontmatter field name." },
                    "value": { "description": "JSON value to assign to the field." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Idempotently append an item to a list or ref_list frontmatter field.",
                "required": ["op", "field", "value"],
                "properties": {
                    "op": { "type": "string", "const": "append", "description": "Operation name ('append')." },
                    "field": { "type": "string", "description": "List or ref_list frontmatter field name." },
                    "value": { "description": "Scalar item value to append." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Remove an item from a list or ref_list frontmatter field.",
                "required": ["op", "field", "value"],
                "properties": {
                    "op": { "type": "string", "const": "remove", "description": "Operation name ('remove')." },
                    "field": { "type": "string", "description": "List or ref_list frontmatter field name." },
                    "value": { "description": "Scalar item value to remove." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Remove an optional frontmatter field completely.",
                "required": ["op", "field"],
                "properties": {
                    "op": { "type": "string", "const": "unset", "description": "Operation name ('unset')." },
                    "field": { "type": "string", "description": "Optional frontmatter field name to remove." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Replace body text under an existing Markdown heading.",
                "required": ["op", "heading", "content"],
                "properties": {
                    "op": { "type": "string", "const": "replace_section", "description": "Operation name ('replace_section')." },
                    "heading": { "type": "string", "description": "Heading title or slug to replace." },
                    "content": { "type": "string", "description": "Replacement Markdown content." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Append body text to a Markdown heading, creating it if absent.",
                "required": ["op", "heading", "content"],
                "properties": {
                    "op": { "type": "string", "const": "append_section", "description": "Operation name ('append_section')." },
                    "heading": { "type": "string", "description": "Heading title or slug to append to." },
                    "content": { "type": "string", "description": "Markdown content to append." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Replace a paragraph carrying a trailing ^block-id while preserving its ^block-id anchor.",
                "required": ["op", "block_id", "content"],
                "properties": {
                    "op": { "type": "string", "const": "replace_block", "description": "Operation name ('replace_block')." },
                    "block_id": { "type": "string", "description": "Target block anchor ID (with or without leading '^')." },
                    "content": { "type": "string", "description": "Replacement paragraph Markdown." }
                },
                "additionalProperties": false
            },
            {
                "type": "object",
                "description": "Replace the entire Markdown body while preserving YAML frontmatter bytes verbatim.",
                "required": ["op", "content"],
                "properties": {
                    "op": { "type": "string", "const": "replace_body", "description": "Operation name ('replace_body')." },
                    "content": { "type": "string", "description": "Replacement Markdown body content." }
                },
                "additionalProperties": false
            }
        ]
    })
}

pub(crate) fn write_coord_tools() -> Vec<Value> {
    vec![kb_meta_append_tool(), queue_act_tool(), kb_feedback_tool()]
}

fn kb_meta_append_tool() -> Value {
    tool_def(
        "kb_meta_append",
        "Append an epistemic meta record (verification, sweep, challenge, work_log, pass_log, review, absorption, comment), ingest a Proviso JSON payload (from_proviso), or resolve an open challenge (challenge_id).",
        json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "kb": { "type": "string", "description": "Optional knowledge base name when 'id' is unqualified." },
                "id": { "type": "string", "description": "Entry ID or 'kb:id' handle." },
                "kind": {
                    "type": "string",
                    "enum": MetaKind::ALL_NAMES,
                    "description": "Meta record kind (defaults to 'comment', or inferred from 'from_proviso' outcome; ignored when 'challenge_id' resolves an open challenge)."
                },
                "author": { "type": "string", "description": "Actor name recording the event (defaults to caller principal)." },
                "target": { "type": "string", "description": "Anchor target ('entry', 'field:<name>', '^block-id', '#heading', or 'quote'; defaults to 'entry')." },
                "quote": { "type": "string", "description": "Exact quoted phrase from body when target is 'quote'." },
                "source_ref": { "type": "string", "description": "Primary source citation, file path, URL, or docket reference." },
                "source_tier": {
                    "type": "string",
                    "enum": VALID_SOURCE_TIERS,
                    "description": "Source authority tier for 'verification' records: '1A' (archived primary), '1B' (live system of record), '2' (established secondary), or '3' (commentary; cannot promote to verified)."
                },
                "source_hash": { "type": "string", "description": "Content hash of the primary source artifact (e.g. 'sha256:...' or 'blake3:...')." },
                "layer_hash": { "type": "string", "description": "Content hash of the derived/extracted text layer used for verification." },
                "source_locator": { "type": "string", "description": "Pinpoint locator within the primary source (e.g. 'page:4,line:12' or section citation)." },
                "source_excerpt": { "type": "string", "description": "Short verbatim excerpt from the primary source supporting this verification." },
                "as_of": { "type": "string", "description": "Observation date or timestamp (YYYY-MM-DD or RFC3339) when the source was checked." },
                "from_proviso": { "type": "object", "description": "Structured Proviso JSON payload object (Hit for 'verification' or VerifiedAbsence/Hit for 'sweep') to ingest into .kb/meta/." },
                "scope": { "type": "string", "description": "Archive, database, or query scope searched (for 'sweep' records)." },
                "verdict": {
                    "type": "string",
                    "description": "Record verdict: for 'verification' ('verified'|'wrong'|'overstated'|'understated'|'unconfirmed'); for 'sweep' ('negative'|'supports_absence'|'contradicts'|'corroborates'); for 'challenge' ('contested')."
                },
                "resolved": { "type": "boolean", "description": "Marks a challenge/record resolved when appending." },
                "supersedes": { "type": "string", "description": "Existing verification ID ('m-...') to supersede when re-verifying a changed quote or anchor." },
                "challenge_id": { "type": "string", "description": "Existing challenge/contradicting-sweep ID ('m-...') to resolve." },
                "data": { "type": "object", "description": "Additional structured metadata merged with typed verification properties (backwards-compatible with source_tier/source_hash/layer_hash/source_locator/source_excerpt/as_of/retest_after)." },
                "note": { "type": "string", "description": "Human-readable verification, sweep, challenge, or log note (required unless 'from_proviso' is provided)." }
            },
            "additionalProperties": false
        }),
        false,
        false,
    )
}

fn queue_act_tool() -> Value {
    tool_def(
        "queue_act",
        "Act on the multi-agent queue via atomic pull ('pull_next'), WAL leases ('claim', 'heartbeat', 'release'), workflow transitions ('submit', 'review', 'park', 'unpark', 'transition'), non-mutating meta absorption ('absorb'), path-scoped Git commits ('commit'), or index sync ('sync').",
        json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": {
                    "type": "string",
                    "enum": VALID_QUEUE_ACT_ACTIONS,
                    "description": "Action: 'pull_next' (atomically claim top ready item), 'claim', 'heartbeat', 'release', 'submit' (to review_state + work_log + release), 'review' ('approved' or 'changes_requested'; also accepts 'approve'/'request_changes'), 'park' (set parked_awaiting/retest_after), 'unpark' (clear parked_awaiting/retest_after), 'absorb' (append absorption meta without touching .md), 'transition', 'commit' (path-scoped Git commit for entry + .kb/meta/), or 'sync' (refresh SQLite index)."
                },
                "kb": { "type": "string", "description": "Optional knowledge base name filter or disambiguator." },
                "id": { "type": "string", "description": "Entry ID or 'kb:id' handle (required for all actions except 'pull_next', 'sync', and 'commit' when 'ids' is provided)." },
                "ids": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "For 'commit': one or more entry IDs or 'kb:id' handles to path-scoped commit (mutually exclusive with single 'id')." },
                "message": { "type": "string", "description": "For 'commit': non-empty Git commit message." },
                "embed": { "type": "boolean", "description": "For 'sync': also generate semantic vector embeddings (requires the 'semantic' Cargo feature; defaults to false)." },
                "worker_id": { "type": "string", "description": "Worker identifier (required for 'claim' and 'heartbeat'; optional for 'pull_next', 'release', 'transition', 'park', 'unpark', 'submit', 'review', 'absorb')." },
                "run_id": { "type": "string", "description": "Optional worker run or session identifier recorded on 'claim' or 'pull_next'." },
                "ttl_secs": { "type": "integer", "minimum": MIN_LEASE_TTL_SECS, "maximum": MAX_LEASE_TTL_SECS, "description": "Lease time-to-live in seconds (defaults to kb.yaml default_ttl_secs or 1800)." },
                "to_status": { "type": "string", "description": "Target status declared in kb.yaml state_machine (required for 'transition')." },
                "reason": { "type": "string", "description": "Explanation required for guarded state transitions and 'review' change requests (also accepted as fallback note on 'submit')." },
                "note": { "type": "string", "description": "Work summary or absorption note (required for 'absorb', optional for 'submit' and 'review')." },
                "verdict": {
                    "type": "string",
                    "enum": ["approved", "changes_requested", "approve", "request_changes"],
                    "description": "Review verdict for 'review' ('approved' or 'changes_requested'; also accepts 'approve' and 'request_changes')."
                },
                "reviewer": { "type": "string", "description": "Reviewer identifier recorded on 'review' (defaults to principal)." },
                "awaiting": { "type": "string", "description": "Who or what a parked item is awaiting (required for 'park')." },
                "retest_after": { "type": "string", "description": "Optional YYYY-MM-DD retest date for 'park'." },
                "expect_hash": { "type": "string", "description": "Whole-file 'blake3:...' CAS guard hash for 'transition', 'submit', 'review', 'park', or 'unpark'." },
                "dry_run": { "type": "boolean", "description": "For 'unpark' or 'commit': preview diff/paths without mutating disk or Git (defaults to false)." },
                "release_lease": { "type": "boolean", "description": "Whether 'transition' releases the active WAL lease (defaults to true)." },
                "force": { "type": "boolean", "description": "Override active lease ownership checks for 'release', 'transition', 'submit', 'review', 'park', or 'unpark' (defaults to false)." },
                "durable": { "type": "boolean", "description": "Persist 'claim' or 'pull_next' durably on disk (status/assignee + .kb/meta/) so claims survive cache rebuilds (defaults to false)." },
                "exclude_prefixes": { "type": "array", "items": { "type": "string" }, "description": "For 'pull_next': exclude entries whose ID starts with any of these prefixes (case-insensitive)." },
                "leaf_only": { "type": "boolean", "description": "For 'pull_next': exclude container items (referenced via subtask_of/parent, epic-* IDs, or kind=epic/milestone)." }
            },
            "additionalProperties": false
        }),
        false,
        false,
    )
}

fn kb_feedback_tool() -> Value {
    tool_def(
        "kb_feedback",
        "Record an agent or human tool usability friction report (ADR-0005; local stdio callers only — rejected with PERMISSION_DENIED over HTTP token auth).",
        json!({
            "type": "object",
            "required": ["slug", "friction"],
            "properties": {
                "slug": { "type": "string", "description": "Short kebab-case topic slug for YYYY-MM-DD-<slug>.md." },
                "persona": { "type": "string", "description": "Reporter persona ('agent', 'worker', 'reviewer', 'human'; defaults to 'agent')." },
                "context": { "type": "string", "description": "Task or tool context being attempted (defaults to 'mcp')." },
                "friction": { "type": "string", "description": "Friction points, failed expectations, or confusing outputs observed." },
                "worked_well": { "type": "string", "description": "Workflows or outputs that worked smoothly." },
                "dir": { "type": "string", "description": "Target feedback directory (defaults to '<cwd>/feedback')." }
            },
            "additionalProperties": false
        }),
        false,
        false,
    )
}
