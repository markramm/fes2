//! Maps an MCP tool call to an engine `Request`: checks the arguments against the tool's schema,
//! then dispatches by tool name. Also holds the builders for the read tools.

use crate::mcp::args::{
    merge_single_and_list, opt_bool, opt_str, opt_str_list, opt_usize, parse_mcp_where_clauses,
    reject_unknown_for_action, req_str, validate_mcp_args_against_schema, Obj,
};
use crate::mcp::queue_tools::{build_queue_act, build_queue_inspect};
use crate::mcp::read_builders::{build_get, build_meta_list};
use crate::mcp::write_tools::{
    build_create, build_delete, build_feedback, build_meta_append, build_move, build_patch,
    parse_meta_kind,
};
use fes2_model::param_bounds::{
    parse_epistemic_state, parse_search_mode, validate_budget_words, validate_lint_limit,
    validate_lint_severity, validate_neighbor_depth, validate_neighbor_direction,
    validate_neighbor_limit, validate_query_limit, validate_query_offset,
};
use fes2_model::{
    ErrorCode, FesError, LintRequest, NeighborsRequest, OrientRequest, QueryRequest, Request,
    SchemaRequest, SearchMode, SectionRequest,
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

    reject_orient_claim_args(name, &obj)?;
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

/// `kb_orient` is read-only on MCP: lease acquisition lives exclusively in
/// `queue_act(action='claim')`, so the legacy `claim_*` parameters are refused.
fn reject_orient_claim_args(name: &str, obj: &Obj) -> Result<(), FesError> {
    if name != "kb_orient" {
        return Ok(());
    }
    for key in ["claim_worker", "claim_ttl_secs", "claim_durable"] {
        if obj.get(key).is_some_and(|v| !v.is_null()) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "kb_orient is read-only and does not accept '{key}'; use queue_act(action='claim') to acquire a lease"
                ),
            )
            .with_suggestion(
                "Call queue_act with action='claim', id, worker_id, and optional ttl_secs/durable.",
            )
            .with_did_you_mean(vec!["queue_act".to_owned()]));
        }
    }
    Ok(())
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
    Ok(Request::Orient(OrientRequest {
        kb: opt_str(obj, "kb")?,
        profile: opt_str(obj, "profile")?,
        id: opt_str(obj, "id")?,
        budget_words,
        claim_worker: None,
        claim_ttl_secs: None,
        claim_durable: false,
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
    let min_score = crate::mcp::args::opt_f64(obj, "min_score")?;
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
        min_score,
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

/// Keeps an unbounded `kb_lint` on a large KB from flooding an agent's context. The CLI and HTTP
/// RPC stay unlimited, since CI and scripts read every finding.
const DEFAULT_MCP_LINT_LIMIT: usize = 50;

fn build_lint(obj: &Obj) -> Result<Request, FesError> {
    let min_severity = opt_str(obj, "min_severity")?
        .as_deref()
        .map(validate_lint_severity)
        .transpose()?
        .map(str::to_owned);
    let summary = opt_bool(obj, "summary")?.unwrap_or(false);
    let limit = opt_usize(obj, "limit")?
        .map(validate_lint_limit)
        .transpose()?
        .or_else(|| (!summary).then_some(DEFAULT_MCP_LINT_LIMIT));
    Ok(Request::Lint(LintRequest {
        kb: opt_str(obj, "kb")?,
        rules: opt_str_list(obj, "rules")?,
        min_severity,
        limit,
        permissive: opt_bool(obj, "permissive")?.unwrap_or(false),
        summary,
        ungrouped: opt_bool(obj, "ungrouped")?.unwrap_or(false),
    }))
}

#[cfg(test)]
mod tests {
    use super::build_mcp_request;
    use serde_json::json;

    #[test]
    fn kb_orient_rejects_claim_arguments_and_points_at_queue_act() {
        for key in ["claim_worker", "claim_ttl_secs", "claim_durable"] {
            let val = if key == "claim_worker" {
                json!("w")
            } else if key == "claim_durable" {
                json!(true)
            } else {
                json!(60)
            };
            let err = build_mcp_request(
                "kb_orient",
                &json!({"id": "x", key: val}),
                std::path::Path::new("."),
            )
            .unwrap_err();
            assert_eq!(err.code, fes2_model::ErrorCode::InvalidArgument);
            assert!(err.message.contains("queue_act"), "{}", err.message);
        }
        // A null value is still an unknown argument now that kb_orient has no claim_* schema.
        let null_arg = build_mcp_request(
            "kb_orient",
            &json!({"id": "x", "claim_worker": null}),
            std::path::Path::new("."),
        );
        assert!(null_arg.is_err());
        let ok = build_mcp_request("kb_orient", &json!({"id": "x"}), std::path::Path::new("."));
        assert!(ok.is_ok());
    }
}
