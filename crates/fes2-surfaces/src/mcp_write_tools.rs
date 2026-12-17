use crate::mcp_tools::{opt_bool, opt_str, opt_str_list, opt_u64, reject_unknown, req_str, Obj};
use fes2_model::{
    CreateRequest, DeleteRequest, ErrorCode, FeedbackRequest, FesError, MetaAppendRequest,
    MetaKind, MetaResolveRequest, MoveRequest, PatchOp, PatchRequest, QueueAbsorbRequest,
    QueueClaimRequest, QueueHeartbeatRequest, QueueParkRequest, QueuePullNextRequest,
    QueueReleaseRequest, QueueReviewRequest, QueueSubmitRequest, QueueTransitionRequest, Request,
    ReviewVerdict,
};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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
    Ok(Request::Patch(PatchRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        expect_hash: opt_str(obj, "expect_hash")?,
        expect_body_hash: opt_str(obj, "expect_body_hash")?,
        expect_frontmatter_hash: opt_str(obj, "expect_frontmatter_hash")?,
        reason: opt_str(obj, "reason")?,
        ops,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
    }))
}

fn parse_patch_op(val: &Value) -> Result<PatchOp, FesError> {
    if let Some(op_name) = val.get("op").and_then(Value::as_str) {
        let obj = val
            .as_object()
            .ok_or_else(|| FesError::new(ErrorCode::InvalidArgument, "patch op must be object"))?;
        return match op_name {
            "set" => {
                reject_unknown(obj, &["op", "field", "value"])?;
                Ok(PatchOp::Set {
                    field: req_str(obj, "field")?,
                    value: obj.get("value").cloned().unwrap_or(Value::Null),
                })
            }
            "append" => {
                reject_unknown(obj, &["op", "field", "value"])?;
                Ok(PatchOp::Append {
                    field: req_str(obj, "field")?,
                    value: obj.get("value").cloned().unwrap_or(Value::Null),
                })
            }
            "remove" => {
                reject_unknown(obj, &["op", "field", "value"])?;
                Ok(PatchOp::Remove {
                    field: req_str(obj, "field")?,
                    value: obj.get("value").cloned().unwrap_or(Value::Null),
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
            _ => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown patch op '{op_name}'"),
            )
            .with_did_you_mean(
                [
                    "set",
                    "append",
                    "remove",
                    "unset",
                    "replace_section",
                    "append_section",
                    "replace_block",
                    "replace_body",
                ]
                .map(str::to_owned)
                .to_vec(),
            )),
        };
    }
    serde_json::from_value::<PatchOp>(val.clone()).map_err(|e| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid patch operation: {e}"),
        )
    })
}

pub(crate) fn build_move(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "new_rel_path", "dry_run"])?;
    Ok(Request::Move(MoveRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        new_rel_path: req_str(obj, "new_rel_path")?,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
    }))
}

pub(crate) fn build_delete(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "expect_hash", "dry_run", "purge_meta"])?;
    Ok(Request::Delete(DeleteRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        expect_hash: opt_str(obj, "expect_hash")?,
        dry_run: opt_bool(obj, "dry_run")?.unwrap_or(false),
        purge_meta: opt_bool(obj, "purge_meta")?.unwrap_or(false),
    }))
}

pub(crate) fn build_meta_append(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "id",
            "kind",
            "author",
            "target",
            "quote",
            "source_ref",
            "scope",
            "verdict",
            "resolved",
            "supersedes",
            "challenge_id",
            "data",
            "note",
        ],
    )?;
    if let Some(cid) = opt_str(obj, "challenge_id")? {
        return Ok(Request::MetaResolve(MetaResolveRequest {
            kb: opt_str(obj, "kb")?,
            id: req_str(obj, "id")?,
            challenge_id: cid,
            author: opt_str(obj, "author")?.unwrap_or_default(),
            note: req_str(obj, "note")?,
        }));
    }
    let kind_raw = opt_str(obj, "kind")?.unwrap_or_else(|| "comment".to_owned());
    let data = match obj.get("data") {
        None | Some(Value::Null) => BTreeMap::new(),
        Some(Value::Object(m)) => m.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "'data' must be a JSON object",
            ))
        }
    };
    Ok(Request::MetaAppend(MetaAppendRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        author: opt_str(obj, "author")?.unwrap_or_default(),
        kind: parse_meta_kind(&kind_raw)?,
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

pub(crate) fn build_queue_act(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "action",
            "kb",
            "id",
            "worker_id",
            "run_id",
            "ttl_secs",
            "to_status",
            "reason",
            "expect_hash",
            "release_lease",
            "note",
            "verdict",
            "reviewer",
            "awaiting",
            "retest_after",
            "force",
            "durable",
            "exclude_prefixes",
            "leaf_only",
        ],
    )?;
    let action = req_str(obj, "action")?;
    let kb = opt_str(obj, "kb")?;
    let ttl_opt = opt_u64(obj, "ttl_secs")?;
    if ttl_opt == Some(0) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'ttl_secs' must be >= 1",
        ));
    }
    let durable = opt_bool(obj, "durable")?.unwrap_or(false);
    let force = opt_bool(obj, "force")?.unwrap_or(false);
    if action == "pull_next" {
        return Ok(Request::QueuePullNext(QueuePullNextRequest {
            kb,
            worker_id: opt_str(obj, "worker_id")?,
            run_id: opt_str(obj, "run_id")?,
            ttl_secs: ttl_opt.unwrap_or(1800),
            durable,
            exclude_prefixes: opt_str_list(obj, "exclude_prefixes")?,
            leaf_only: opt_bool(obj, "leaf_only")?.unwrap_or(false),
        }));
    }
    let id = req_str(obj, "id")?;
    match action.as_str() {
        "claim" => Ok(Request::QueueClaim(QueueClaimRequest {
            kb,
            id,
            worker_id: req_str(obj, "worker_id")?,
            run_id: opt_str(obj, "run_id")?,
            ttl_secs: ttl_opt.unwrap_or(1800),
            durable,
        })),
        "heartbeat" => Ok(Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb,
            id,
            worker_id: req_str(obj, "worker_id")?,
            ttl_secs: ttl_opt.unwrap_or(1800),
        })),
        "release" => Ok(Request::QueueRelease(QueueReleaseRequest {
            kb,
            id,
            worker_id: opt_str(obj, "worker_id")?,
            force,
        })),
        "submit" | "review" | "park" | "absorb" | "transition" => {
            build_queue_workflow_act(&action, obj, kb, id, force)
        }
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid queue_act action '{action}'"),
        )
        .with_did_you_mean(
            [
                "claim",
                "heartbeat",
                "release",
                "transition",
                "pull_next",
                "submit",
                "review",
                "park",
                "absorb",
            ]
            .map(str::to_owned)
            .to_vec(),
        )),
    }
}

fn build_queue_workflow_act(
    action: &str,
    obj: &Obj,
    kb: Option<String>,
    id: String,
    force: bool,
) -> Result<Request, FesError> {
    match action {
        "submit" => {
            let note = match opt_str(obj, "note")? {
                Some(n) => Some(n),
                None => opt_str(obj, "reason")?,
            };
            Ok(Request::QueueSubmit(QueueSubmitRequest {
                kb,
                id,
                worker_id: opt_str(obj, "worker_id")?,
                note,
                expect_hash: opt_str(obj, "expect_hash")?,
                force,
            }))
        }
        "review" => build_queue_review_act(obj, kb, id, force),
        "park" => Ok(Request::QueuePark(QueueParkRequest {
            kb,
            id,
            worker_id: opt_str(obj, "worker_id")?,
            awaiting: req_str(obj, "awaiting")?,
            retest_after: opt_str(obj, "retest_after")?,
            expect_hash: opt_str(obj, "expect_hash")?,
            force,
        })),
        "absorb" => Ok(Request::QueueAbsorb(QueueAbsorbRequest {
            kb,
            id,
            worker_id: opt_str(obj, "worker_id")?,
            note: req_str(obj, "note")?,
        })),
        _ => Ok(Request::QueueTransition(QueueTransitionRequest {
            kb,
            id,
            to_status: req_str(obj, "to_status")?,
            worker_id: opt_str(obj, "worker_id")?,
            reason: opt_str(obj, "reason")?,
            expect_hash: opt_str(obj, "expect_hash")?,
            release_lease: opt_bool(obj, "release_lease")?.unwrap_or(true),
            force,
        })),
    }
}

fn build_queue_review_act(
    obj: &Obj,
    kb: Option<String>,
    id: String,
    force: bool,
) -> Result<Request, FesError> {
    let verdict_raw = req_str(obj, "verdict")?;
    let verdict = match verdict_raw.trim().to_ascii_lowercase().as_str() {
        "approved" => ReviewVerdict::Approved,
        "changes_requested" => ReviewVerdict::ChangesRequested,
        _ => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid review verdict '{verdict_raw}'"),
            )
            .with_did_you_mean(
                ["approved", "changes_requested"]
                    .map(str::to_owned)
                    .to_vec(),
            ));
        }
    };
    let reviewer = match opt_str(obj, "reviewer")? {
        Some(r) => Some(r),
        None => opt_str(obj, "worker_id")?,
    };
    let reason = match opt_str(obj, "reason")? {
        Some(r) => Some(r),
        None => opt_str(obj, "note")?,
    };
    Ok(Request::QueueReview(QueueReviewRequest {
        kb,
        id,
        verdict,
        reviewer,
        reason,
        expect_hash: opt_str(obj, "expect_hash")?,
        force,
    }))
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
    let dir = opt_str(obj, "dir")?.map_or_else(|| cwd.join("feedback"), PathBuf::from);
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
    match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
        "verification" => Ok(MetaKind::Verification),
        "sweep" => Ok(MetaKind::Sweep),
        "challenge" => Ok(MetaKind::Challenge),
        "work_log" => Ok(MetaKind::WorkLog),
        "pass_log" => Ok(MetaKind::PassLog),
        "review" => Ok(MetaKind::Review),
        "absorption" => Ok(MetaKind::Absorption),
        "comment" => Ok(MetaKind::Comment),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("unknown meta kind '{raw}'"),
        )
        .with_did_you_mean(
            [
                "verification",
                "sweep",
                "challenge",
                "work_log",
                "pass_log",
                "review",
                "absorption",
                "comment",
            ]
            .map(str::to_owned)
            .to_vec(),
        )),
    }
}
