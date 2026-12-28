//! Builds engine requests for the MCP write tools: create, patch, move, delete, meta append
//! (including a Proviso payload) and feedback.

use crate::mcp::args::{
    opt_bool, opt_str, opt_str_list, reject_unknown, reject_unknown_for_action, req_str, Obj,
};
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, FeedbackRequest, FesError, MetaAppendRequest,
    MetaIngestProvisoRequest, MetaKind, MetaResolveRequest, MoveRequest, PatchOp, PatchRequest,
    ProvisoIngestMode, Request,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const PROMOTED_META_DATA_KEYS: &[&str] = &[
    "source_tier",
    "source_hash",
    "layer_hash",
    "source_locator",
    "source_excerpt",
    "as_of",
];

pub(crate) fn build_create(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "entry_type",
            "id",
            "title",
            "summary",
            "tags",
            "fields",
            "body",
            "dry_run",
        ],
    )?;
    let fields = match obj.get("fields") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(map)) => map.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "'fields' must be a JSON object",
            ))
        }
    };
    Ok(Request::Create(CreateRequest {
        kb: opt_str(obj, "kb")?,
        entry_type: opt_str(obj, "entry_type")?.unwrap_or_else(|| "note".to_owned()),
        id: opt_str(obj, "id")?,
        title: req_str(obj, "title")?,
        summary: opt_str(obj, "summary")?,
        tags: opt_str_list(obj, "tags")?,
        fields,
        body: opt_str(obj, "body")?.unwrap_or_default(),
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
    }))
}

pub(crate) fn build_patch(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "id",
            "expect_hash",
            "expect_body_hash",
            "expect_frontmatter_hash",
            "reason",
            "ops",
            "dry_run",
        ],
    )?;
    let raw_ops = obj.get("ops").and_then(Value::as_array).ok_or_else(|| {
        FesError::new(ErrorCode::InvalidArgument, "kb_patch requires 'ops' array")
    })?;
    let mut ops = Vec::with_capacity(raw_ops.len());
    for item in raw_ops {
        ops.push(parse_patch_op(item)?);
    }
    if ops.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "kb_patch 'ops' must not be empty",
        ));
    }
    let expect_hash = opt_str(obj, "expect_hash")?;
    let expect_body_hash = opt_str(obj, "expect_body_hash")?;
    let expect_frontmatter_hash = opt_str(obj, "expect_frontmatter_hash")?;
    let has_destructive_body = ops.iter().any(|op| {
        matches!(
            op,
            PatchOp::ReplaceBody { .. } | PatchOp::ReplaceSection { .. }
        )
    });
    if has_destructive_body
        && expect_hash.as_deref().is_none_or(|s| s.trim().is_empty())
        && expect_body_hash
            .as_deref()
            .is_none_or(|s| s.trim().is_empty())
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "kb_patch with 'replace_body' or 'replace_section' requires 'expect_hash' (or 'expect_body_hash')",
        )
        .with_suggestion(
            "Call kb_get (without max_body_lines; or kb_orient when body_truncated is false) first to obtain an untruncated content_hash (or body_hash) and pass it as expect_hash.",
        ));
    }
    Ok(Request::Patch(PatchRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        expect_hash,
        expect_body_hash,
        expect_frontmatter_hash,
        reason: opt_str(obj, "reason")?,
        ops,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
        force: false,
        validate_link_targets: false,
    }))
}

fn parse_patch_op(val: &Value) -> Result<PatchOp, FesError> {
    let obj = val
        .as_object()
        .ok_or_else(|| FesError::new(ErrorCode::InvalidArgument, "patch op must be object"))?;
    let op_name = obj.get("op").and_then(Value::as_str).ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            "patch op object requires string field 'op'",
        )
    })?;
    let req_val = |o: &Obj| -> Result<Value, FesError> {
        o.get("value").cloned().ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("patch op '{op_name}' requires field 'value'"),
            )
        })
    };
    match op_name {
        "set" => {
            reject_unknown(obj, &["op", "field", "value"])?;
            Ok(PatchOp::Set {
                field: req_str(obj, "field")?,
                value: req_val(obj)?,
            })
        }
        "append" => {
            reject_unknown(obj, &["op", "field", "value"])?;
            Ok(PatchOp::Append {
                field: req_str(obj, "field")?,
                value: req_val(obj)?,
            })
        }
        "remove" => {
            reject_unknown(obj, &["op", "field", "value"])?;
            Ok(PatchOp::Remove {
                field: req_str(obj, "field")?,
                value: req_val(obj)?,
            })
        }
        "unset" => {
            reject_unknown(obj, &["op", "field"])?;
            Ok(PatchOp::Unset {
                field: req_str(obj, "field")?,
            })
        }
        "replace_section" => {
            reject_unknown(obj, &["op", "heading", "content"])?;
            Ok(PatchOp::ReplaceSection {
                heading: req_str(obj, "heading")?,
                content: req_str(obj, "content")?,
            })
        }
        "append_section" => {
            reject_unknown(obj, &["op", "heading", "content"])?;
            Ok(PatchOp::AppendSection {
                heading: req_str(obj, "heading")?,
                content: req_str(obj, "content")?,
            })
        }
        "replace_block" => {
            reject_unknown(obj, &["op", "block_id", "content"])?;
            Ok(PatchOp::ReplaceBlock {
                block_id: req_str(obj, "block_id")?,
                content: req_str(obj, "content")?,
            })
        }
        "replace_body" => {
            reject_unknown(obj, &["op", "content"])?;
            Ok(PatchOp::ReplaceBody {
                content: req_str(obj, "content")?,
            })
        }
        _ => Err(fes2_model::param_bounds::invalid_enum_error(
            "patch op",
            op_name,
            &[
                "set",
                "append",
                "remove",
                "unset",
                "replace_section",
                "append_section",
                "replace_block",
                "replace_body",
            ],
        )),
    }
}

pub(crate) fn build_move(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "new_rel_path", "expect_hash", "dry_run"])?;
    let expect_hash = opt_str(obj, "expect_hash")?;
    if expect_hash.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "kb_move requires 'expect_hash' CAS precondition",
        )
        .with_suggestion(
            "Call kb_get (without max_body_lines; or kb_orient when body_truncated is false) first to obtain an untruncated content_hash and pass it as expect_hash.",
        ));
    }
    Ok(Request::Move(MoveRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        new_rel_path: req_str(obj, "new_rel_path")?,
        expect_hash,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
        force: false,
    }))
}

pub(crate) fn build_delete(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "expect_hash", "dry_run", "purge_meta"])?;
    let expect_hash = opt_str(obj, "expect_hash")?;
    if expect_hash.as_deref().is_none_or(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "kb_delete requires 'expect_hash' CAS precondition",
        )
        .with_suggestion(
            "Call kb_get (without max_body_lines; or kb_orient when body_truncated is false) first to obtain an untruncated content_hash and pass it as expect_hash.",
        ));
    }
    Ok(Request::Delete(DeleteRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        expect_hash,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
        purge_meta: opt_bool(obj, "purge_meta")?.unwrap_or(false),
        force: false,
    }))
}

pub(crate) fn build_meta_append(obj: &Obj) -> Result<Request, FesError> {
    if let Some(cid) = opt_str(obj, "challenge_id")? {
        reject_unknown_for_action(
            obj,
            "kb_meta_append",
            "resolve",
            &["kb", "id", "challenge_id", "author", "note"],
        )?;
        return Ok(Request::MetaResolve(MetaResolveRequest {
            kb: opt_str(obj, "kb")?,
            id: req_str(obj, "id")?,
            challenge_id: cid,
            author: opt_str(obj, "author")?.unwrap_or_default(),
            note: req_str(obj, "note")?,
        }));
    }
    let mut data = parse_meta_data_object(obj)?;
    if let Some(payload) = obj.get("from_proviso").filter(|v| !v.is_null()) {
        return build_meta_from_proviso(obj, payload.clone(), &data);
    }
    let kind_raw = opt_str(obj, "kind")?.unwrap_or_else(|| "comment".to_owned());
    let kind = parse_meta_kind(&kind_raw)?;
    merge_promoted_meta_fields(obj, kind, &mut data)?;
    Ok(Request::MetaAppend(MetaAppendRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        author: opt_str(obj, "author")?.unwrap_or_default(),
        kind,
        target: opt_str(obj, "target")?.unwrap_or_else(|| "entry".to_owned()),
        quote: opt_str(obj, "quote")?,
        source_ref: opt_str(obj, "source_ref")?,
        scope: opt_str(obj, "scope")?,
        verdict: opt_str(obj, "verdict")?,
        resolved: opt_bool(obj, "resolved")?.unwrap_or(false),
        supersedes: opt_str(obj, "supersedes")?,
        data,
        note: req_str(obj, "note")?,
    }))
}

fn parse_meta_data_object(obj: &Obj) -> Result<BTreeMap<String, Value>, FesError> {
    match obj.get("data") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(m)) => Ok(m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "'data' must be a JSON object",
        )),
    }
}

fn merge_promoted_meta_fields(
    obj: &Obj,
    kind: MetaKind,
    data: &mut BTreeMap<String, Value>,
) -> Result<(), FesError> {
    for &key in PROMOTED_META_DATA_KEYS {
        let Some(top_val) = opt_str(obj, key)? else {
            continue;
        };
        let allowed_kind =
            kind == MetaKind::Verification || (key == "as_of" && kind == MetaKind::Sweep);
        if !allowed_kind {
            let suggested = if key == "as_of" {
                vec!["verification".to_owned(), "sweep".to_owned()]
            } else {
                vec!["verification".to_owned()]
            };
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "verification argument '{key}' is not valid for kb_meta_append kind '{}'; pass kind='verification'",
                    kind.as_str()
                ),
            )
            .with_did_you_mean(suggested));
        }
        if let Some(existing) = data.get(key).filter(|v| !v.is_null()) {
            let Some(existing_str) = existing.as_str() else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("meta data field '{key}' must be a string"),
                ));
            };
            if existing_str != top_val.as_str() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "conflicting values for '{key}' at top level and inside 'data'; specify only one"
                    ),
                ));
            }
        }
        data.insert(key.to_owned(), Value::String(top_val));
    }
    Ok(())
}

fn resolve_proviso_str_field(
    obj: &Obj,
    data: &BTreeMap<String, Value>,
    key: &str,
) -> Result<Option<String>, FesError> {
    let top = opt_str(obj, key)?;
    let from_data = match data.get(key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("meta data field '{key}' must be a string"),
            ))
        }
    };
    match (top, from_data) {
        (Some(t), Some(d)) if t != d => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "conflicting values for '{key}' at top level and inside 'data'; specify only one"
            ),
        )),
        (Some(t), _) => Ok(Some(t)),
        (None, d) => Ok(d),
    }
}

fn validate_proviso_data_keys(
    mode: ProvisoIngestMode,
    data: &BTreeMap<String, Value>,
) -> Result<(), FesError> {
    let (label, allowed): (&str, &[&str]) = match mode {
        ProvisoIngestMode::Verify => (
            "from_proviso(verification)",
            &[
                "source_tier",
                "source_hash",
                "layer_hash",
                "source_locator",
                "source_excerpt",
                "as_of",
                "retest_after",
            ],
        ),
        ProvisoIngestMode::Sweep => ("from_proviso(sweep)", &["retest_after"]),
    };
    for (key, val) in data {
        if val.is_null() {
            continue;
        }
        if !allowed.iter().any(|a| a == key) {
            let (best, ranked) = fes2_model::param_bounds::rank_suggestions(key, allowed);
            let msg = match best {
                Some(ref closest) => format!(
                    "meta data field '{key}' is not supported for kb_meta_append {label}; did you mean '{closest}'?"
                ),
                None => format!(
                    "meta data field '{key}' is not supported for kb_meta_append {label}"
                ),
            };
            return Err(FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked));
        }
    }
    Ok(())
}

fn validate_proviso_top_keys(mode: ProvisoIngestMode, obj: &Obj) -> Result<(), FesError> {
    match mode {
        ProvisoIngestMode::Verify => reject_unknown_for_action(
            obj,
            "kb_meta_append",
            "from_proviso(verification)",
            &[
                "kb",
                "id",
                "kind",
                "author",
                "target",
                "quote",
                "source_ref",
                "source_tier",
                "source_hash",
                "layer_hash",
                "source_locator",
                "source_excerpt",
                "as_of",
                "from_proviso",
                "verdict",
                "supersedes",
                "data",
                "note",
            ],
        ),
        ProvisoIngestMode::Sweep => reject_unknown_for_action(
            obj,
            "kb_meta_append",
            "from_proviso(sweep)",
            &[
                "kb",
                "id",
                "kind",
                "author",
                "target",
                "quote",
                "from_proviso",
                "scope",
                "verdict",
                "data",
                "note",
            ],
        ),
    }
}

fn build_meta_from_proviso(
    obj: &Obj,
    payload: Value,
    data: &BTreeMap<String, Value>,
) -> Result<Request, FesError> {
    if !payload.is_object() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'from_proviso' must be a JSON object",
        ));
    }
    let mode = match opt_str(obj, "kind")? {
        Some(raw) => match parse_meta_kind(&raw)? {
            MetaKind::Verification => ProvisoIngestMode::Verify,
            MetaKind::Sweep => ProvisoIngestMode::Sweep,
            other @ (MetaKind::Challenge
            | MetaKind::WorkLog
            | MetaKind::PassLog
            | MetaKind::Review
            | MetaKind::Absorption
            | MetaKind::Comment) => {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                    "'from_proviso' is only supported for kind 'verification' or 'sweep', got '{}'",
                    other.as_str()
                ),
                )
                .with_did_you_mean(vec!["verification".to_owned(), "sweep".to_owned()]))
            }
        },
        None => infer_proviso_mode(&payload),
    };
    validate_proviso_top_keys(mode, obj)?;
    validate_proviso_data_keys(mode, data)?;
    let retest_after = match data.get("retest_after") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "meta data field 'retest_after' must be a string",
            ))
        }
    };
    Ok(Request::MetaIngestProviso(MetaIngestProvisoRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        mode,
        payload,
        target: opt_str(obj, "target")?,
        quote: opt_str(obj, "quote")?,
        source_ref: opt_str(obj, "source_ref")?,
        source_tier: resolve_proviso_str_field(obj, data, "source_tier")?,
        source_hash: resolve_proviso_str_field(obj, data, "source_hash")?,
        layer_hash: resolve_proviso_str_field(obj, data, "layer_hash")?,
        locator: resolve_proviso_str_field(obj, data, "source_locator")?,
        excerpt: resolve_proviso_str_field(obj, data, "source_excerpt")?,
        verdict: opt_str(obj, "verdict")?,
        as_of: resolve_proviso_str_field(obj, data, "as_of")?,
        supersedes: opt_str(obj, "supersedes")?,
        author: opt_str(obj, "author")?,
        note: opt_str(obj, "note")?,
        scope: opt_str(obj, "scope")?,
        retest_after,
    }))
}

fn infer_proviso_mode(payload: &Value) -> ProvisoIngestMode {
    let outcome = payload
        .get("outcome")
        .or_else(|| payload.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let normalized: String = outcome
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if normalized == "verifiedabsence" {
        ProvisoIngestMode::Sweep
    } else {
        ProvisoIngestMode::Verify
    }
}

pub(crate) fn build_feedback(obj: &Obj, cwd: &Path) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "slug",
            "persona",
            "context",
            "friction",
            "worked_well",
            "dir",
        ],
    )?;
    let dir = match opt_str(obj, "dir")? {
        Some(raw) => {
            let p = PathBuf::from(raw);
            if p.is_relative() {
                cwd.join(p)
            } else {
                p
            }
        }
        None => cwd.join("feedback"),
    };
    Ok(Request::Feedback(FeedbackRequest {
        dir,
        slug: req_str(obj, "slug")?,
        persona: opt_str(obj, "persona")?.unwrap_or_else(|| "agent".to_owned()),
        command_context: opt_str(obj, "context")?.unwrap_or_else(|| "mcp".to_owned()),
        friction: req_str(obj, "friction")?,
        worked_well: opt_str(obj, "worked_well")?,
    }))
}

pub(crate) fn parse_meta_kind(raw: &str) -> Result<MetaKind, FesError> {
    MetaKind::parse(raw)
}
