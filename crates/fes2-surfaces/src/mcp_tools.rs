use crate::mcp_schemas::tool_definitions;
use crate::mcp_write_tools::{
    build_create, build_delete, build_feedback, build_meta_append, build_move, build_patch,
    build_queue_act, parse_meta_kind,
};
use fes2_model::param_bounds::{
    invalid_enum_error, parse_epistemic_state, parse_search_mode, rank_suggestions,
    unknown_argument_error, validate_budget_words, validate_lease_ttl_secs, validate_lint_limit,
    validate_lint_severity, validate_max_body_lines, validate_neighbor_depth,
    validate_neighbor_direction, validate_neighbor_limit, validate_query_limit,
    validate_query_offset, validate_queue_limit, VALID_QUEUE_INSPECT_ACTIONS,
};
use fes2_model::{
    ErrorCode, FesError, GetRequest, LintRequest, MetaListRequest, NeighborsRequest, OrientRequest,
    QueryRequest, QueueAsksRequest, QueueBoardRequest, QueueCheckReadyRequest, QueueOldestRequest,
    QueuePulseRequest, QueueReadyRequest, QueueRetestDueRequest, QueueReviewQueueRequest, Request,
    SearchMode, SectionRequest, WhereClause,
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

    validate_mcp_args_against_schema(name, &obj)?;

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
        )),
    }
}

fn validate_mcp_args_against_schema(name: &str, obj: &Obj) -> Result<(), FesError> {
    let defs = tool_definitions();
    let Some(tool) = defs
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some(name))
    else {
        let tool_names: Vec<&str> = defs
            .iter()
            .filter_map(|t| t.get("name").and_then(Value::as_str))
            .collect();
        let (best, ranked) = rank_suggestions(name, &tool_names);
        let msg = match best {
            Some(ref closest) => format!("unknown MCP tool '{name}'; did you mean '{closest}'?"),
            None => format!("unknown MCP tool '{name}'"),
        };
        return Err(FesError::new(ErrorCode::InvalidArgument, msg).with_did_you_mean(ranked));
    };
    let Some(props) = tool
        .get("inputSchema")
        .and_then(|s| s.get("properties"))
        .and_then(Value::as_object)
    else {
        return Ok(());
    };
    let allowed: Vec<&str> = props.keys().map(String::as_str).collect();
    for (key, val) in obj {
        let Some(prop_schema) = props.get(key) else {
            return Err(unknown_argument_error(key, &allowed));
        };
        if val.is_null() {
            continue;
        }
        validate_mcp_prop_value(key, val, prop_schema)?;
    }
    Ok(())
}

fn validate_mcp_prop_value(key: &str, val: &Value, prop_schema: &Value) -> Result<(), FesError> {
    let Some(expected_ty) = prop_schema.get("type").and_then(Value::as_str) else {
        return Ok(());
    };
    match expected_ty {
        "boolean" if !val.is_boolean() => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "argument '{key}' must be a JSON boolean (true or false), not coerced from {val}"
                ),
            ));
        }
        "integer" => {
            let Some(n) = val.as_u64() else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("argument '{key}' must be a non-negative integer"),
                ));
            };
            if let Some(min) = prop_schema.get("minimum").and_then(Value::as_u64) {
                if n < min {
                    return Err(FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("argument '{key}' must be >= {min}"),
                    ));
                }
            }
            if let Some(max) = prop_schema.get("maximum").and_then(Value::as_u64) {
                if n > max {
                    return Err(FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("argument '{key}' ({n}) exceeds maximum {max}"),
                    ));
                }
            }
        }
        "string" if !val.is_string() => {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("argument '{key}' must be a string"),
            ));
        }
        "array" => {
            let Some(items) = val.as_array() else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("argument '{key}' must be an array"),
                ));
            };
            if let Some(min_items) = prop_schema.get("minItems").and_then(Value::as_u64) {
                if (items.len() as u64) < min_items {
                    return Err(FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("argument '{key}' must contain at least {min_items} item(s)"),
                    ));
                }
            }
            if let Some(item_schema) = prop_schema.get("items") {
                for (idx, item) in items.iter().enumerate() {
                    validate_mcp_prop_value(&format!("{key}[{idx}]"), item, item_schema)?;
                }
            }
        }
        "object" => {
            let Some(map) = val.as_object() else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("argument '{key}' must be a JSON object"),
                ));
            };
            if let Some(sub_props) = prop_schema.get("properties").and_then(Value::as_object) {
                if prop_schema
                    .get("additionalProperties")
                    .and_then(Value::as_bool)
                    == Some(false)
                {
                    let allowed: Vec<&str> = sub_props.keys().map(String::as_str).collect();
                    for sub_key in map.keys() {
                        if !sub_props.contains_key(sub_key) {
                            return Err(unknown_argument_error(sub_key, &allowed));
                        }
                    }
                }
                for (sub_key, sub_val) in map {
                    if let Some(sub_schema) = sub_props.get(sub_key) {
                        if !sub_val.is_null() {
                            validate_mcp_prop_value(
                                &format!("{key}.{sub_key}"),
                                sub_val,
                                sub_schema,
                            )?;
                        }
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn build_orient(obj: &Obj) -> Result<Request, FesError> {
    let budget_words = opt_usize(obj, "budget_words")?
        .map(validate_budget_words)
        .transpose()?;
    let claim_ttl_secs = opt_u64(obj, "claim_ttl_secs")?
        .map(validate_lease_ttl_secs)
        .transpose()?;
    Ok(Request::Orient(OrientRequest {
        kb: opt_str(obj, "kb")?,
        profile: opt_str(obj, "profile")?,
        id: opt_str(obj, "id")?,
        budget_words,
        claim_worker: opt_str(obj, "claim_worker")?,
        claim_ttl_secs,
        claim_durable: opt_bool(obj, "claim_durable")?.unwrap_or(false),
        cold_copy: opt_bool(obj, "cold_copy")?.unwrap_or(false),
        strip_sections: opt_str_list(obj, "strip_sections")?,
        from_index: opt_bool(obj, "from_index")?.unwrap_or(false),
    }))
}

fn build_query(obj: &Obj) -> Result<Request, FesError> {
    let mode = match opt_str(obj, "mode")? {
        Some(raw) => parse_search_mode(&raw)?,
        None => SearchMode::Lexical,
    };
    let rerank = opt_bool(obj, "rerank")?.unwrap_or(false);
    let where_clauses = parse_mcp_where_clauses(obj)?;
    let epistemic_filter = match opt_str(obj, "epistemic")? {
        Some(raw) => Some(parse_epistemic_state(&raw)?),
        None => None,
    };
    let (_, raw_meta_kinds) = merge_single_and_list(obj, "meta_kind", "meta_kinds")?;
    let mut meta_kinds = Vec::with_capacity(raw_meta_kinds.len());
    for raw in &raw_meta_kinds {
        let canonical = parse_meta_kind(raw)?.as_str().to_owned();
        if !meta_kinds.contains(&canonical) {
            meta_kinds.push(canonical);
        }
    }
    let has_meta = opt_bool(obj, "has_meta")?.unwrap_or(false) || !meta_kinds.is_empty();
    let (entry_type, entry_types) = merge_single_and_list(obj, "entry_type", "entry_types")?;
    let (tag, tags) = merge_single_and_list(obj, "tag", "tags")?;
    let group_by = opt_str(obj, "group_by")?;
    let facets_only = opt_bool(obj, "facets_only")?.unwrap_or(false);
    let allow_zero = facets_only || group_by.as_deref().is_some_and(|g| !g.trim().is_empty());
    let limit = validate_query_limit(opt_usize(obj, "limit")?.unwrap_or(25), allow_zero)?;
    let offset = validate_query_offset(opt_usize(obj, "offset")?.unwrap_or(0))?;
    Ok(Request::Query(QueryRequest {
        kbs: opt_str_list(obj, "kbs")?,
        text: opt_str(obj, "text")?,
        mode,
        rerank,
        entry_type,
        entry_types,
        exclude_types: opt_str_list(obj, "exclude_types")?,
        tag,
        tags,
        exclude_tags: opt_str_list(obj, "exclude_tags")?,
        exclude_kbs: opt_str_list(obj, "exclude_kbs")?,
        where_clauses,
        epistemic_filter,
        has_meta,
        meta_kinds,
        group_by,
        sort: opt_str(obj, "sort")?,
        since: opt_str(obj, "since")?,
        until: opt_str(obj, "until")?,
        include_fields: opt_bool(obj, "include_fields")?.unwrap_or(false),
        with_meta_fields: opt_bool(obj, "with_meta_fields")?.unwrap_or(false),
        fields: opt_str_list(obj, "fields")?,
        facets_only,
        limit,
        offset,
    }))
}

fn build_get(obj: &Obj) -> Result<Request, FesError> {
    let kb = opt_str(obj, "kb")?;
    let max_body_lines = opt_usize(obj, "max_body_lines")?
        .map(validate_max_body_lines)
        .transpose()?;
    let include_fields = opt_bool(obj, "include_fields")?.unwrap_or(true);
    let with_meta_fields = opt_bool(obj, "with_meta_fields")?.unwrap_or(false);
    let from_index = opt_bool(obj, "from_index")?.unwrap_or(false);
    let outline = opt_bool(obj, "outline")?.unwrap_or(false);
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
                    with_meta_fields,
                    from_index,
                    outline,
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
        with_meta_fields,
        from_index,
        outline,
    }))
}

fn build_section(obj: &Obj) -> Result<Request, FesError> {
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
    let depth = opt_usize(obj, "depth")?
        .map(validate_neighbor_depth)
        .transpose()?;
    let limit = opt_usize(obj, "limit")?
        .map(validate_neighbor_limit)
        .transpose()?;
    let direction = opt_str(obj, "direction")?
        .as_deref()
        .map(validate_neighbor_direction)
        .transpose()?
        .map(str::to_owned);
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
    let min_severity = opt_str(obj, "min_severity")?
        .as_deref()
        .map(validate_lint_severity)
        .transpose()?
        .map(str::to_owned);
    let limit = opt_usize(obj, "limit")?
        .map(validate_lint_limit)
        .transpose()?;
    Ok(Request::Lint(LintRequest {
        kb: opt_str(obj, "kb")?,
        rules: opt_str_list(obj, "rules")?,
        min_severity,
        limit,
        permissive: opt_bool(obj, "permissive")?.unwrap_or(false),
        summary: opt_bool(obj, "summary")?.unwrap_or(false),
    }))
}

fn build_meta_list(obj: &Obj) -> Result<Request, FesError> {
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

fn build_queue_inspect(obj: &Obj) -> Result<Request, FesError> {
    let action = opt_str(obj, "action")?.unwrap_or_else(|| "board".to_owned());
    let kb = opt_str(obj, "kb")?;
    if action == "board" {
        let limit = opt_usize(obj, "limit")?
            .map(|l| validate_queue_limit(l, true))
            .transpose()?;
        return Ok(Request::QueueBoard(QueueBoardRequest {
            kb,
            limit,
            lane: opt_str(obj, "lane")?,
            summary: opt_bool(obj, "summary")?.unwrap_or(false),
            include_settled: opt_bool(obj, "include_settled")?.unwrap_or(false),
        }));
    }
    let limit_opt = opt_usize(obj, "limit")?
        .map(|l| validate_queue_limit(l, true))
        .transpose()?;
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
                exclude_prefixes: opt_str_list(obj, "exclude_prefixes")?,
                leaf_only: opt_bool(obj, "leaf_only")?.unwrap_or(false),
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
        _ => Err(invalid_enum_error(
            "queue_inspect action",
            &action,
            VALID_QUEUE_INSPECT_ACTIONS,
        )),
    }
}

pub(crate) fn reject_unknown(obj: &Obj, allowed: &[&str]) -> Result<(), FesError> {
    for key in obj.keys() {
        if !allowed.iter().any(|a| a == key) {
            return Err(unknown_argument_error(key, allowed));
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
