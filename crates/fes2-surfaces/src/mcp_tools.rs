use crate::mcp_write_tools::{
    build_create, build_delete, build_feedback, build_meta_append, build_move, build_patch,
    build_queue_act,
};
use fes2_model::{
    EpistemicState, ErrorCode, FesError, GetRequest, LintRequest, MetaKind, MetaListRequest,
    NeighborsRequest, OrientRequest, QueryRequest, QueueBoardRequest, QueuePulseRequest,
    QueueReadyRequest, Request, SectionRequest,
};
use serde_json::{Map, Value};
use std::path::Path;

pub(crate) type Obj = Map<String, Value>;

pub fn build_mcp_request(name: &str, args: &Value, cwd: &Path) -> Result<Request, FesError> {
    let obj = match args {
        Value::Null => Map::new(),
        Value::Object(m) => m.clone(),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "MCP tool arguments must be a JSON object",
            ))
        }
    };

    match name {
        "kb_orient" => build_orient(&obj),
        "kb_query" => build_query(&obj),
        "kb_get" => build_get(&obj),
        "kb_section" => build_section(&obj),
        "kb_neighbors" => build_neighbors(&obj),
        "kb_meta_list" => build_meta_list(&obj),
        "kb_lint" => {
            reject_unknown(&obj, &["kb"])?;
            Ok(Request::Lint(LintRequest {
                kb: opt_str(&obj, "kb")?,
                ..LintRequest::default()
            }))
        }
        "queue_inspect" => build_queue_inspect(&obj),
        "kb_create" => build_create(&obj),
        "kb_patch" => build_patch(&obj),
        "kb_move" => build_move(&obj),
        "kb_delete" => build_delete(&obj),
        "kb_meta_append" => build_meta_append(&obj),
        "queue_act" => build_queue_act(&obj),
        "kb_feedback" => build_feedback(&obj, cwd),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("unknown MCP tool '{name}'"),
        )
        .with_did_you_mean(
            crate::mcp_schemas::tool_definitions()
                .into_iter()
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
                .collect(),
        )),
    }
}

fn build_orient(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "profile",
            "id",
            "budget_words",
            "claim_worker",
            "claim_ttl_secs",
        ],
    )?;
    Ok(Request::Orient(OrientRequest {
        kb: opt_str(obj, "kb")?,
        profile: opt_str(obj, "profile")?,
        id: opt_str(obj, "id")?,
        budget_words: opt_usize(obj, "budget_words")?,
        claim_worker: opt_str(obj, "claim_worker")?,
        claim_ttl_secs: opt_u64(obj, "claim_ttl_secs")?,
    }))
}

fn build_query(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kbs",
            "text",
            "entry_type",
            "tag",
            "where",
            "epistemic",
            "group_by",
            "limit",
            "offset",
        ],
    )?;
    let mut where_clauses = Vec::new();
    for raw in opt_str_list(obj, "where")? {
        let Some((k, v)) = raw.split_once('=') else {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid where clause '{raw}'; expected FIELD=VALUE"),
            ));
        };
        where_clauses.push((k.trim().to_owned(), v.trim().to_owned()));
    }
    let epistemic_filter = match opt_str(obj, "epistemic")? {
        Some(raw) => Some(parse_epistemic(&raw)?),
        None => None,
    };
    Ok(Request::Query(QueryRequest {
        kbs: opt_str_list(obj, "kbs")?,
        text: opt_str(obj, "text")?,
        entry_type: opt_str(obj, "entry_type")?,
        tag: opt_str(obj, "tag")?,
        where_clauses,
        epistemic_filter,
        group_by: opt_str(obj, "group_by")?,
        limit: opt_usize(obj, "limit")?.unwrap_or(25),
        offset: opt_usize(obj, "offset")?.unwrap_or(0),
        ..QueryRequest::default()
    }))
}

fn build_get(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "ids", "max_body_lines"])?;
    let kb = opt_str(obj, "kb")?;
    let max_body_lines = opt_usize(obj, "max_body_lines")?;
    let ids = opt_str_list(obj, "ids")?;
    if !ids.is_empty() {
        return Ok(Request::GetMany(
            ids.into_iter()
                .map(|id| GetRequest {
                    kb: kb.clone(),
                    id,
                    max_body_lines,
                    ..GetRequest::default()
                })
                .collect(),
        ));
    }
    let id = req_str(obj, "id")?;
    Ok(Request::Get(GetRequest {
        kb,
        id,
        max_body_lines,
        ..GetRequest::default()
    }))
}

fn build_section(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "heading", "block"])?;
    Ok(Request::Section(SectionRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        heading: opt_str(obj, "heading")?,
        block: opt_str(obj, "block")?,
    }))
}

fn build_neighbors(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id"])?;
    Ok(Request::Neighbors(NeighborsRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        ..NeighborsRequest::default()
    }))
}

fn build_meta_list(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "kind"])?;
    let kind = match opt_str(obj, "kind")? {
        Some(raw) => Some(parse_meta_kind(&raw)?),
        None => None,
    };
    Ok(Request::MetaList(MetaListRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        kind,
    }))
}

fn build_queue_inspect(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["action", "kb", "limit", "since"])?;
    let action = opt_str(obj, "action")?.unwrap_or_else(|| "board".to_owned());
    let kb = opt_str(obj, "kb")?;
    match action.as_str() {
        "board" => Ok(Request::QueueBoard(QueueBoardRequest { kb })),
        "ready" => Ok(Request::QueueReady(QueueReadyRequest {
            kb,
            limit: opt_usize(obj, "limit")?.unwrap_or(20),
        })),
        "pulse" => {
            let since_val = opt_str(obj, "since")?;
            let limit = opt_usize(obj, "limit")?.unwrap_or(50);
            let req: QueuePulseRequest = serde_json::from_value(serde_json::json!({
                "kb": kb,
                "since": since_val,
                "limit": limit
            }))
            .map_err(|e| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("invalid queue pulse arguments: {e}"),
                )
            })?;
            Ok(Request::QueuePulse(req))
        }
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid queue_inspect action '{action}'"),
        )
        .with_did_you_mean(["board", "ready", "pulse"].map(str::to_owned).to_vec())),
    }
}

pub(crate) fn reject_unknown(obj: &Obj, allowed: &[&str]) -> Result<(), FesError> {
    for key in obj.keys() {
        if !allowed.iter().any(|a| a == key) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown argument '{key}'"),
            )
            .with_did_you_mean(allowed.iter().map(|s| (*s).to_owned()).collect()));
        }
    }
    Ok(())
}

pub(crate) fn req_str(obj: &Obj, key: &str) -> Result<String, FesError> {
    opt_str(obj, key)?.ok_or_else(|| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("missing required string argument '{key}'"),
        )
    })
}

pub(crate) fn opt_str(obj: &Obj, key: &str) -> Result<Option<String>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a string"),
        )),
    }
}

pub(crate) fn opt_bool(obj: &Obj, key: &str) -> Result<Option<bool>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be a boolean"),
        )),
    }
}

pub(crate) fn opt_u64(obj: &Obj, key: &str) -> Result<Option<u64>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n.as_u64().map(Some).ok_or_else(|| {
            FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be a non-negative integer"),
            )
        }),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be an integer"),
        )),
    }
}

pub(crate) fn opt_usize(obj: &Obj, key: &str) -> Result<Option<usize>, FesError> {
    opt_u64(obj, key)?
        .map(|v| {
            usize::try_from(v).map_err(|_| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("argument '{key}' overflows usize"),
                )
            })
        })
        .transpose()
}

pub(crate) fn opt_str_list(obj: &Obj, key: &str) -> Result<Vec<String>, FesError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(arr)) => arr
            .iter()
            .map(|v| {
                v.as_str().map(str::to_owned).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("array '{key}' elements must be strings"),
                    )
                })
            })
            .collect(),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("argument '{key}' must be an array of strings"),
        )),
    }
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

fn parse_epistemic(raw: &str) -> Result<EpistemicState, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "verified" => Ok(EpistemicState::Verified),
        "supported" => Ok(EpistemicState::Supported),
        "unverified" => Ok(EpistemicState::Unverified),
        "stale" => Ok(EpistemicState::Stale),
        "contested" => Ok(EpistemicState::Contested),
        "refuted" => Ok(EpistemicState::Refuted),
        "compromised" => Ok(EpistemicState::Compromised),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("unknown epistemic filter '{raw}'"),
        )
        .with_did_you_mean(
            [
                "verified",
                "supported",
                "unverified",
                "stale",
                "contested",
                "refuted",
                "compromised",
            ]
            .map(str::to_owned)
            .to_vec(),
        )),
    }
}
