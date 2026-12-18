//! MCP request builders for `kb_get` and `kb_meta_list` (including `view: "claims"`).

use crate::mcp_tools::{opt_bool, opt_str, opt_str_list, opt_usize, req_str, Obj};
use crate::mcp_write_tools::parse_meta_kind;
use fes2_model::param_bounds::{invalid_enum_error, validate_max_body_lines};
use fes2_model::{ClaimsRequest, ErrorCode, FesError, GetRequest, MetaListRequest, Request};

pub(crate) const VALID_META_LIST_VIEWS: &[&str] = &["meta", "claims"];

pub(crate) fn build_get(obj: &Obj) -> Result<Request, FesError> {
    let kb = opt_str(obj, "kb")?;
    let max_body_lines = opt_usize(obj, "max_body_lines")?
        .map(validate_max_body_lines)
        .transpose()?;
    let include_fields = opt_bool(obj, "include_fields")?.unwrap_or(true);
    let with_meta_fields = opt_bool(obj, "with_meta_fields")?.unwrap_or(false);
    let from_index = opt_bool(obj, "from_index")?.unwrap_or(false);
    let outline = opt_bool(obj, "outline")?.unwrap_or(false);
    let include = opt_str_list(obj, "include")?;
    let fields = opt_str_list(obj, "fields")?;
    if !include_fields && !fields.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot combine include_fields=false with non-empty 'fields'",
        ));
    }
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
                    include: include.clone(),
                    fields: fields.clone(),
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
        include,
        fields,
    }))
}

pub(crate) fn build_meta_list(obj: &Obj) -> Result<Request, FesError> {
    let view = opt_str(obj, "view")?.unwrap_or_else(|| "meta".to_owned());
    let kb = opt_str(obj, "kb")?;
    let id = req_str(obj, "id")?;
    match view.as_str() {
        "meta" => {
            if obj.get("claim_outcome").is_some_and(|v| !v.is_null())
                || obj.get("claim_read").is_some_and(|v| !v.is_null())
                || obj.get("claim_type").is_some_and(|v| !v.is_null())
            {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "arguments 'claim_outcome', 'claim_read', and 'claim_type' require view='claims'",
                ));
            }
            let kind = match opt_str(obj, "kind")? {
                Some(raw) => Some(parse_meta_kind(&raw)?),
                None => None,
            };
            Ok(Request::MetaList(MetaListRequest { kb, id, kind }))
        }
        "claims" => {
            if obj.get("kind").is_some_and(|v| !v.is_null()) {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "argument 'kind' is only valid when view='meta'",
                ));
            }
            Ok(Request::Claims(ClaimsRequest {
                kb,
                id,
                outcome: opt_str(obj, "claim_outcome")?,
                read: opt_str(obj, "claim_read")?,
                claim_type: opt_str(obj, "claim_type")?,
            }))
        }
        other => Err(invalid_enum_error("view", other, VALID_META_LIST_VIEWS)),
    }
}
