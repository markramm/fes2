use crate::mcp_args::{
    merge_single_and_list, opt_bool, opt_str, opt_str_list, opt_u64, opt_usize,
    parse_mcp_where_clauses, reject_unknown_for_action, req_str, validate_mcp_args_against_schema,
    Obj,
};
use crate::mcp_queue_tools::{build_queue_act, build_queue_inspect};
use crate::mcp_write_tools::{
    build_create, build_delete, build_feedback, build_meta_append, build_move, build_patch,
    parse_meta_kind,
};
use fes2_model::param_bounds::{
    parse_epistemic_state, parse_search_mode, validate_budget_words, validate_lease_ttl_secs,
    validate_lint_limit, validate_lint_severity, validate_max_body_lines, validate_neighbor_depth,
    validate_neighbor_direction, validate_neighbor_limit, validate_query_limit,
    validate_query_offset,
};
use fes2_model::{
    ErrorCode, FesError, GetRequest, LintRequest, MetaListRequest, MetaStaleDiffRequest,
    NeighborsRequest, OrientRequest, QueryRequest, Request, SchemaRequest, SearchMode,
    SectionRequest,
};
use serde_json::{Map, Value};
use std::path::Path;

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

fn build_orient(obj: &Obj) -> Result<Request, FesError> {
    let schema_only_opt = opt_bool(obj, "schema_only")?;
    let entry_type = opt_str(obj, "entry_type")?;
    if schema_only_opt == Some(false) && entry_type.is_some() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "argument 'entry_type' cannot be combined with 'schema_only=false' on kb_orient",
        ));
    }
    if schema_only_opt == Some(true) || entry_type.is_some() {
        reject_unknown_for_action(
            obj,
            "kb_orient",
            "schema_only",
            &["kb", "schema_only", "entry_type"],
        )?;
        return Ok(Request::Schema(SchemaRequest {
            kb: opt_str(obj, "kb")?,
            entry_type,
        }));
    }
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
    let (_, kbs) = merge_single_and_list(obj, "kb", "kbs")?;
    let (entry_type, entry_types) = merge_single_and_list(obj, "entry_type", "entry_types")?;
    let (tag, tags) = merge_single_and_list(obj, "tag", "tags")?;
    let group_by = opt_str(obj, "group_by")?;
    let facets_only = opt_bool(obj, "facets_only")?.unwrap_or(false);
    let allow_zero = facets_only || group_by.as_deref().is_some_and(|g| !g.trim().is_empty());
    let limit = validate_query_limit(opt_usize(obj, "limit")?.unwrap_or(25), allow_zero)?;
    let offset = validate_query_offset(opt_usize(obj, "offset")?.unwrap_or(0))?;
    Ok(Request::Query(QueryRequest {
        kbs,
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
    let stale_diff = opt_bool(obj, "stale_diff")?.unwrap_or(false);
    if stale_diff {
        reject_unknown_for_action(
            obj,
            "kb_meta_list",
            "stale_diff",
            &["kb", "id", "stale_diff", "record_id"],
        )?;
        return Ok(Request::MetaStaleDiff(MetaStaleDiffRequest {
            kb: opt_str(obj, "kb")?,
            id: req_str(obj, "id")?,
            record_id: opt_str(obj, "record_id")?,
        }));
    }
    reject_unknown_for_action(
        obj,
        "kb_meta_list",
        "list",
        &["kb", "id", "kind", "stale_only", "stale_diff"],
    )?;
    let kind = match opt_str(obj, "kind")? {
        Some(raw) => Some(parse_meta_kind(&raw)?),
        None => None,
    };
    Ok(Request::MetaList(MetaListRequest {
        kb: opt_str(obj, "kb")?,
        id: req_str(obj, "id")?,
        kind,
        stale_only: opt_bool(obj, "stale_only")?.unwrap_or(false),
    }))
}
