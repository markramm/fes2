use crate::mcp_write_tools::{
    build_create, build_delete, build_feedback, build_meta_append, build_move, build_patch,
    build_queue_act, parse_meta_kind,
};
use fes2_model::{
    EpistemicState, ErrorCode, FesError, GetRequest, LintRequest, MetaListRequest,
    NeighborsRequest, OrientRequest, QueryRequest, QueueAsksRequest, QueueBoardRequest,
    QueueCheckReadyRequest, QueueOldestRequest, QueuePulseRequest, QueueReadyRequest,
    QueueRetestDueRequest, QueueReviewQueueRequest, Request, SearchMode, SectionRequest,
    WhereClause,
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
        "kb_lint" => build_lint(&obj),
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
    reject_unknown_csv(
        obj,
        "kb,profile,id,budget_words,claim_worker,claim_ttl_secs,claim_durable,cold_copy,from_index",
    )?;
    let budget_words = opt_min_usize(obj, "budget_words", 1)?;
    let claim_ttl_secs = opt_u64(obj, "claim_ttl_secs")?;
    if claim_ttl_secs == Some(0) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'claim_ttl_secs' must be >= 1",
        ));
    }
    Ok(Request::Orient(OrientRequest {
        kb: opt_str(obj, "kb")?,
        profile: opt_str(obj, "profile")?,
        id: opt_str(obj, "id")?,
        budget_words,
        claim_worker: opt_str(obj, "claim_worker")?,
        claim_ttl_secs,
        claim_durable: opt_bool(obj, "claim_durable")?.unwrap_or(false),
        cold_copy: opt_bool(obj, "cold_copy")?.unwrap_or(false),
        from_index: opt_bool(obj, "from_index")?.unwrap_or(false),
    }))
}

fn build_query(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown_csv(
        obj,
        "kbs,text,mode,rerank,entry_type,entry_types,tag,tags,where,epistemic,group_by,sort,since,until,include_fields,fields,facets_only,limit,offset",
    )?;
    let mode = match opt_str(obj, "mode")? {
        Some(raw) => parse_search_mode(&raw)?,
        None => SearchMode::Lexical,
    };
    let rerank = opt_bool(obj, "rerank")?.unwrap_or(false);
    let where_clauses = parse_mcp_where_clauses(obj)?;
    let epistemic_filter = match opt_str(obj, "epistemic")? {
        Some(raw) => Some(parse_epistemic(&raw)?),
        None => None,
    };
    let (entry_type, entry_types) = merge_single_and_list(obj, "entry_type", "entry_types")?;
    let (tag, tags) = merge_single_and_list(obj, "tag", "tags")?;
    let group_by = opt_str(obj, "group_by")?;
    let facets_only = opt_bool(obj, "facets_only")?.unwrap_or(false);
    let min_limit = usize::from(group_by.is_none() && !facets_only);
    let limit = opt_min_usize(obj, "limit", min_limit)?.unwrap_or(25);
    Ok(Request::Query(QueryRequest {
        kbs: opt_str_list(obj, "kbs")?,
        text: opt_str(obj, "text")?,
        mode,
        rerank,
        entry_type,
        entry_types,
        tag,
        tags,
        where_clauses,
        epistemic_filter,
        group_by,
        sort: opt_str(obj, "sort")?,
        since: opt_str(obj, "since")?,
        until: opt_str(obj, "until")?,
        include_fields: opt_bool(obj, "include_fields")?.unwrap_or(false),
        fields: opt_str_list(obj, "fields")?,
        facets_only,
        limit,
        offset: opt_usize(obj, "offset")?.unwrap_or(0),
    }))
}

fn build_get(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "id",
            "ids",
            "max_body_lines",
            "include_fields",
            "from_index",
        ],
    )?;
    let kb = opt_str(obj, "kb")?;
    let max_body_lines = opt_min_usize(obj, "max_body_lines", 1)?;
    let include_fields = opt_bool(obj, "include_fields")?.unwrap_or(true);
    let from_index = opt_bool(obj, "from_index")?.unwrap_or(false);
    let has_ids = obj.get("ids").is_some_and(|v| !v.is_null());
    if has_ids {
        if obj.get("id").is_some_and(|v| !v.is_null()) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "specify either 'id' or 'ids', not both",
            ));
        }
        let ids = opt_str_list(obj, "ids")?;
        if ids.is_empty() {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "argument 'ids' must not be empty",
            ));
        }
        return Ok(Request::GetMany(
            ids.into_iter()
                .map(|id| GetRequest {
                    kb: kb.clone(),
                    id,
                    max_body_lines,
                    include_fields,
                    from_index,
                })
                .collect(),
        ));
    }
    let id = req_str(obj, "id")?;
    Ok(Request::Get(GetRequest {
        kb,
        id,
        max_body_lines,
        include_fields,
        from_index,
    }))
}

fn build_section(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(obj, &["kb", "id", "heading", "block"])?;
    let heading = opt_str(obj, "heading")?;
    let block = opt_str(obj, "block")?;
    if heading.is_none() && block.is_none() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "kb_section requires either 'heading' or 'block' argument",
        ));
    }
    Ok(Request::Section(SectionRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        heading,
        block,
    }))
}

fn build_neighbors(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &["kb", "id", "depth", "direction", "relations", "limit"],
    )?;
    let depth = opt_min_usize(obj, "depth", 1)?;
    let limit = opt_min_usize(obj, "limit", 1)?;
    let direction = match opt_str(obj, "direction")? {
        Some(raw) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "out" | "in" | "both") {
                return Err(invalid_enum_err("direction", &raw, &["out", "in", "both"]));
            }
            Some(norm)
        }
        None => None,
    };
    Ok(Request::Neighbors(NeighborsRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        depth,
        direction,
        relations: opt_str_list(obj, "relations")?,
        limit,
    }))
}

fn build_lint(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown(
        obj,
        &[
            "kb",
            "rules",
            "min_severity",
            "limit",
            "permissive",
            "summary",
        ],
    )?;
    let min_severity = match opt_str(obj, "min_severity")? {
        Some(raw) => {
            let norm = raw.trim().to_ascii_lowercase();
            if !matches!(norm.as_str(), "error" | "warning") {
                return Err(invalid_enum_err(
                    "min_severity",
                    &raw,
                    &["error", "warning"],
                ));
            }
            Some(norm)
        }
        None => None,
    };
    Ok(Request::Lint(LintRequest {
        kb: opt_str(obj, "kb")?,
        rules: opt_str_list(obj, "rules")?,
        min_severity,
        limit: opt_min_usize(obj, "limit", 1)?,
        permissive: opt_bool(obj, "permissive")?.unwrap_or(false),
        summary: opt_bool(obj, "summary")?.unwrap_or(false),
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

fn merge_single_and_list(
    obj: &Obj,
    single_key: &str,
    list_key: &str,
) -> Result<(Option<String>, Vec<String>), FesError> {
    let single = opt_str(obj, single_key)?;
    let mut list = opt_str_list(obj, list_key)?;
    if let Some(s) = &single {
        if !list.iter().any(|x| x == s) {
            list.push(s.clone());
        }
    }
    let resolved = single.or_else(|| (list.len() == 1).then(|| list[0].clone()));
    Ok((resolved, list))
}

fn invalid_enum_err(kind: &str, raw: &str, allowed: &[&str]) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("unknown {kind} '{raw}'"),
    )
    .with_did_you_mean(allowed.iter().map(|s| (*s).to_owned()).collect())
}

fn build_queue_inspect(obj: &Obj) -> Result<Request, FesError> {
    reject_unknown_csv(
        obj,
        "action,kb,id,limit,lane,summary,include_settled,since,undated,for,kind,include_future_retest,entry_type,entry_types,tag,tags,where",
    )?;
    let action = opt_str(obj, "action")?.unwrap_or_else(|| "board".to_owned());
    let kb = opt_str(obj, "kb")?;
    if action == "board" {
        return Ok(Request::QueueBoard(QueueBoardRequest {
            kb,
            limit: opt_usize(obj, "limit")?,
            lane: opt_str(obj, "lane")?,
            summary: opt_bool(obj, "summary")?.unwrap_or(false),
            include_settled: opt_bool(obj, "include_settled")?.unwrap_or(false),
        }));
    }
    let limit_opt = opt_min_usize(obj, "limit", 1)?;
    match action.as_str() {
        "ready" => {
            let (_, entry_types) = merge_single_and_list(obj, "entry_type", "entry_types")?;
            let (_, tags) = merge_single_and_list(obj, "tag", "tags")?;
            Ok(Request::QueueReady(QueueReadyRequest {
                kb,
                limit: limit_opt.unwrap_or(20),
                include_future_retest: opt_bool(obj, "include_future_retest")?.unwrap_or(false),
                entry_types,
                tags,
                where_clauses: parse_mcp_where_clauses(obj)?,
            }))
        }
        "check_ready" => Ok(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb,
            id: req_str(obj, "id")?,
        })),
        "review_queue" => Ok(Request::QueueReviewQueue(QueueReviewQueueRequest {
            kb,
            limit: limit_opt.unwrap_or(25),
        })),
        "oldest" => Ok(Request::QueueOldest(QueueOldestRequest {
            kb,
            limit: limit_opt.unwrap_or(25),
        })),
        "retest_due" => Ok(Request::QueueRetestDue(QueueRetestDueRequest {
            kb,
            undated: opt_bool(obj, "undated")?.unwrap_or(false),
            limit: limit_opt.unwrap_or(25),
        })),
        "asks" => Ok(Request::QueueAsks(QueueAsksRequest {
            kb,
            for_actor: opt_str(obj, "for")?,
            kind: opt_str(obj, "kind")?,
            limit: limit_opt.unwrap_or(25),
        })),
        "pulse" => Ok(Request::QueuePulse(QueuePulseRequest {
            kb,
            since: opt_str(obj, "since")?
                .as_deref()
                .map(QueuePulseRequest::parse_since)
                .transpose()?,
            limit: limit_opt.unwrap_or(50),
        })),
        _ => Err(invalid_enum_err(
            "queue_inspect action",
            &action,
            &[
                "board",
                "ready",
                "pulse",
                "check_ready",
                "review_queue",
                "oldest",
                "retest_due",
                "asks",
            ],
        )),
    }
}

fn reject_unknown_csv(obj: &Obj, allowed_csv: &str) -> Result<(), FesError> {
    let allowed: Vec<&str> = allowed_csv.split(',').collect();
    reject_unknown(obj, &allowed)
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

pub(crate) fn opt_min_usize(obj: &Obj, key: &str, min: usize) -> Result<Option<usize>, FesError> {
    let val = opt_usize(obj, key)?;
    if let Some(n) = val {
        if n < min {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be >= {min}"),
            ));
        }
    }
    Ok(val)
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

fn parse_mcp_where_clauses(obj: &Obj) -> Result<Vec<WhereClause>, FesError> {
    match obj.get("where") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                serde_json::from_value::<WhereClause>(item.clone()).map_err(|err| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid 'where' clause: {err}"),
                    )
                })
            })
            .collect(),
        Some(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'where' must be an array of filter expressions or {target, op, value} objects",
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
        _ => Err(invalid_enum_err(
            "meta kind",
            raw,
            &[
                "verification",
                "sweep",
                "challenge",
                "work_log",
                "pass_log",
                "review",
                "absorption",
                "comment",
            ],
        )),
    }
}
fn parse_search_mode(raw: &str) -> Result<SearchMode, FesError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lexical" => Ok(SearchMode::Lexical),
        "semantic" => Ok(SearchMode::Semantic),
        "hybrid" => Ok(SearchMode::Hybrid),
        _ => Err(invalid_enum_err(
            "search mode",
            raw,
            &["lexical", "semantic", "hybrid"],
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
        _ => Err(invalid_enum_err(
            "epistemic filter",
            raw,
            &[
                "verified",
                "supported",
                "unverified",
                "stale",
                "contested",
                "refuted",
                "compromised",
            ],
        )),
    }
}
