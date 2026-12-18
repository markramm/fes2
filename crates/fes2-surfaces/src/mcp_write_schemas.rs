use crate::mcp_schemas::{bool_prop, list_prop, str_prop, tool_def};
use fes2_model::param_bounds::{
    MAX_LEASE_TTL_SECS, MIN_LEASE_TTL_SECS, VALID_QUEUE_ACT_ACTIONS, VALID_SOURCE_TIERS,
};
use fes2_model::MetaKind;
use serde_json::{json, Value};

pub(crate) fn write_entry_tools() -> Vec<Value> {
    vec![
        tool_def(
            "kb_create",
            "Create a schema-validated Markdown entry.",
            json!({
                "type": "object",
                "required": ["title"],
                "properties": {
                    "kb": str_prop("Target KB."),
                    "entry_type": str_prop("kb.yaml type (default 'note')."),
                    "id": str_prop("ID slug (default from title)."),
                    "title": str_prop("Entry title."),
                    "summary": str_prop("One-line summary."),
                    "tags": list_prop("Tags."),
                    "fields": { "type": "object", "description": "Frontmatter fields." },
                    "body": str_prop("Markdown body."),
                    "dry_run": bool_prop("Preview only.")
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_patch",
            "Surgically patch frontmatter, headings, ^blocks or body (blake3 CAS guards).",
            json!({
                "type": "object",
                "required": ["id", "ops"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Entry ID or 'kb:id'."),
                    "expect_hash": str_prop("Untruncated whole-file 'blake3:...' hash from kb_get; required for replace_body/replace_section unless expect_body_hash is set."),
                    "expect_body_hash": str_prop("Body-only 'blake3:...' guard."),
                    "expect_frontmatter_hash": str_prop("Frontmatter-only 'blake3:...' guard."),
                    "reason": str_prop("Reason for guarded transitions."),
                    "ops": {
                        "type": "array",
                        "minItems": 1,
                        "description": "Ordered patch operations.",
                        "items": patch_op_item_schema()
                    },
                    "dry_run": bool_prop("Preview only.")
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_move",
            "Move an entry to a new .md path in its KB.",
            json!({
                "type": "object",
                "required": ["id", "new_rel_path", "expect_hash"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Entry ID or 'kb:id'."),
                    "new_rel_path": str_prop("New relative '.md' path."),
                    "expect_hash": str_prop("Untruncated 'blake3:...' hash from kb_get."),
                    "dry_run": bool_prop("Preview only.")
                },
                "additionalProperties": false
            }),
            false,
            false,
        ),
        tool_def(
            "kb_delete",
            "Delete an entry; keeps a .kb/meta/ tombstone unless purge_meta.",
            json!({
                "type": "object",
                "required": ["id", "expect_hash"],
                "properties": {
                    "kb": str_prop("KB name."),
                    "id": str_prop("Entry ID or 'kb:id'."),
                    "expect_hash": str_prop("Untruncated 'blake3:...' hash from kb_get."),
                    "dry_run": bool_prop("Preview only."),
                    "purge_meta": bool_prop("Also delete the .kb/meta/ ledger.")
                },
                "additionalProperties": false
            }),
            false,
            true,
        ),
    ]
}

fn patch_op(op: &str, extra: Value, required: &[&str]) -> Value {
    let mut props = serde_json::Map::new();
    props.insert("op".to_owned(), json!({ "const": op }));
    if let Value::Object(map) = extra {
        props.extend(map);
    }
    let mut req = vec!["op"];
    req.extend_from_slice(required);
    json!({ "required": req, "properties": props })
}

fn patch_op_item_schema() -> Value {
    let field = json!({ "field": { "type": "string" } });
    let field_value = json!({ "field": { "type": "string" }, "value": {} });
    let heading_content =
        json!({ "heading": { "type": "string" }, "content": { "type": "string" } });
    json!({
        "oneOf": [
            patch_op("set", field_value.clone(), &["field", "value"]),
            patch_op("append", field_value.clone(), &["field", "value"]),
            patch_op("remove", field_value, &["field", "value"]),
            patch_op("unset", field, &["field"]),
            patch_op("replace_section", heading_content.clone(), &["heading", "content"]),
            patch_op("append_section", heading_content, &["heading", "content"]),
            patch_op(
                "replace_block",
                json!({ "block_id": { "type": "string" }, "content": { "type": "string" } }),
                &["block_id", "content"],
            ),
            patch_op("replace_body", json!({ "content": { "type": "string" } }), &["content"]),
        ]
    })
}

pub(crate) fn write_coord_tools() -> Vec<Value> {
    vec![kb_meta_append_tool(), queue_act_tool(), kb_feedback_tool()]
}

fn kb_meta_append_tool() -> Value {
    tool_def(
        "kb_meta_append",
        "Append an epistemic meta record, ingest a Proviso payload (from_proviso) or resolve a challenge (challenge_id).",
        json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "kb": str_prop("KB name."),
                "id": str_prop("Entry ID or 'kb:id'."),
                "kind": { "type": "string", "enum": MetaKind::ALL_NAMES, "description": "Default 'comment' (or from from_proviso)." },
                "author": str_prop("Actor (default: caller)."),
                "target": str_prop("'entry' (default), 'field:<name>', '^block-id', '#heading' or 'quote'."),
                "quote": str_prop("Exact phrase for target='quote'."),
                "source_ref": str_prop("Source citation, path, URL or docket."),
                "source_tier": { "type": "string", "enum": VALID_SOURCE_TIERS, "description": "1A archived primary, 1B live record, 2 secondary, 3 commentary (cannot verify)." },
                "source_hash": str_prop("Source hash ('sha256:...'/'blake3:...')."),
                "layer_hash": str_prop("Hash of the extracted text layer."),
                "source_locator": str_prop("Pinpoint locator ('page:4,line:12')."),
                "source_excerpt": str_prop("Verbatim excerpt."),
                "as_of": str_prop("Date checked (YYYY-MM-DD/RFC3339)."),
                "from_proviso": { "type": "object", "description": "Proviso payload (Hit; VerifiedAbsence for sweep)." },
                "scope": str_prop("Sweep scope searched."),
                "verdict": str_prop("verification: verified|wrong|overstated|understated|unconfirmed; sweep: negative|supports_absence|contradicts|corroborates; challenge: contested."),
                "resolved": bool_prop("Mark resolved."),
                "supersedes": str_prop("Verification ID ('m-...') superseded."),
                "challenge_id": str_prop("Challenge ID ('m-...') to resolve."),
                "data": { "type": "object", "description": "Extra structured metadata." },
                "note": str_prop("Note (required unless from_proviso).")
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
        "Queue mutations: leases (claim, heartbeat, release, pull_next), workflow (submit, review, park, unpark, transition), absorb, commit, sync.",
        json!({
            "type": "object",
            "required": ["action"],
            "properties": {
                "action": { "type": "string", "enum": VALID_QUEUE_ACT_ACTIONS, "description": "pull_next claims the top ready item; absorb appends meta only." },
                "kb": str_prop("KB name filter."),
                "id": str_prop("Entry ID or 'kb:id' (not for pull_next, sync, commit-with-ids)."),
                "ids": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "commit: entry IDs (not with 'id')." },
                "message": str_prop("commit: Git message."),
                "embed": bool_prop("sync: also build embeddings."),
                "worker_id": str_prop("Required for claim/heartbeat; optional for transition, park, unpark, submit, review, absorb, release, pull_next."),
                "run_id": str_prop("Run/session ID for claim/pull_next."),
                "ttl_secs": { "type": "integer", "minimum": MIN_LEASE_TTL_SECS, "maximum": MAX_LEASE_TTL_SECS, "description": "Lease TTL seconds (default 1800)." },
                "to_status": str_prop("transition: target status."),
                "reason": str_prop("Reason for guarded transitions/change requests."),
                "note": str_prop("absorb: required; submit/review: optional."),
                "verdict": { "type": "string", "enum": ["approved", "changes_requested"], "description": "review verdict." },
                "reviewer": str_prop("review: reviewer (default: caller)."),
                "awaiting": str_prop("park: what it awaits (required)."),
                "retest_after": str_prop("park: YYYY-MM-DD retest date."),
                "expect_hash": str_prop("Whole-file 'blake3:...' CAS hash."),
                "dry_run": bool_prop("unpark/commit: preview only."),
                "release_lease": bool_prop("transition: release lease (default true)."),
                "force": bool_prop("Override lease ownership."),
                "durable": bool_prop("claim/pull_next: persist claim on disk."),
                "exclude_prefixes": list_prop("pull_next: skip IDs with these prefixes."),
                "leaf_only": bool_prop("pull_next: skip containers.")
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
        "Record a tool-usability friction report (local stdio only).",
        json!({
            "type": "object",
            "required": ["slug", "friction"],
            "properties": {
                "slug": str_prop("Kebab-case slug."),
                "persona": str_prop("agent (default), worker, reviewer, human."),
                "context": str_prop("Context (default 'mcp')."),
                "friction": str_prop("Friction observed."),
                "worked_well": str_prop("What worked smoothly."),
                "dir": str_prop("Directory (default '<cwd>/feedback').")
            },
            "additionalProperties": false
        }),
        false,
        false,
    )
}
