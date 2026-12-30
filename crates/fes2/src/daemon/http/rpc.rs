//! `POST /api/v2/rpc` runs one engine request, `POST /api/v2/rpc/batch` runs up to 64 in order,
//! and `POST /mcp` carries MCP over HTTP.
//!
//! Over HTTP a move, a delete or a body or section replacement must supply `expect_hash`, and
//! `force` is refused.

use crate::daemon::auth::is_json_content_type;
use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::http::wire::{
    write_json_response, write_unsupported_media_type, HttpRequest, HttpStream,
};
use crate::daemon::DaemonState;
use crate::mcp::handle_mcp_message_with;
use crate::mcp::json_rpc::unsupported_version_error;
use crate::render::json::{entry_fields_hide_mask, rpc_envelope_to_json_value_with_mask};
use fes2_model::{ErrorCode, FesError, PatchOp, Principal, Request, RpcEnvelope};
use serde_json::{json, Value};
use std::io::Write;

pub(crate) const MAX_HTTP_RPC_BATCH_LEN: usize = 64;

fn execute_rpc_to_envelope_value(
    state: &DaemonState,
    principal: &Principal,
    parsed: Request,
) -> Value {
    let hide_mask = entry_fields_hide_mask(&parsed);
    let env = match validate_http_destructive_cas(&parsed)
        .and_then(|()| state.execute_and_broadcast(principal, parsed))
    {
        Ok(out) => RpcEnvelope::success(out),
        Err(err) => RpcEnvelope::failure(err),
    };
    rpc_envelope_to_json_value_with_mask(&env, hide_mask.as_ref())
}

pub(crate) fn handle_rpc(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    if !is_json_content_type(&req.headers) {
        write_unsupported_media_type(stream, origin);
        return;
    }
    let parsed: Request = match serde_json::from_slice(&req.body) {
        Ok(r) => r,
        Err(err) => {
            let env = RpcEnvelope::failure(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid Request JSON: {err}"),
            ));
            write_json_response(
                stream,
                400,
                "Bad Request",
                &serde_json::to_value(env).unwrap_or(Value::Null),
                None,
                origin,
            );
            return;
        }
    };
    let env_val = execute_rpc_to_envelope_value(state, principal, parsed);
    write_json_response(stream, 200, "OK", &env_val, None, origin);
}

pub(crate) fn handle_rpc_batch(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    if !is_json_content_type(&req.headers) {
        write_unsupported_media_type(stream, origin);
        return;
    }
    let items = match parse_batch_array(&req.body) {
        Ok(arr) => arr,
        Err(err) => {
            let env = RpcEnvelope::failure(err);
            write_json_response(
                stream,
                400,
                "Bad Request",
                &serde_json::to_value(env).unwrap_or(Value::Null),
                None,
                origin,
            );
            return;
        }
    };
    let mut results = Vec::with_capacity(items.len());
    for (idx, item) in items.into_iter().enumerate() {
        let env_val = match serde_json::from_value::<Request>(item) {
            Ok(parsed) => execute_rpc_to_envelope_value(state, principal, parsed),
            Err(err) => serde_json::to_value(RpcEnvelope::failure(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid Request JSON at batch index {idx}: {err}"),
            )))
            .unwrap_or(Value::Null),
        };
        results.push(env_val);
    }
    write_json_response(
        stream,
        200,
        "OK",
        &serde_json::to_value(results).unwrap_or(Value::Null),
        None,
        origin,
    );
}

fn parse_batch_array(body: &[u8]) -> Result<Vec<Value>, FesError> {
    let val: Value = serde_json::from_slice(body).map_err(|err| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid batch JSON body: {err}"),
        )
    })?;
    let Value::Array(items) = val else {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "batch RPC body must be a JSON array of Request objects",
        ));
    };
    if items.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "batch RPC array must contain at least 1 Request object",
        ));
    }
    if items.len() > MAX_HTTP_RPC_BATCH_LEN {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "batch RPC size {} exceeds maximum of {MAX_HTTP_RPC_BATCH_LEN} requests",
                items.len()
            ),
        ));
    }
    Ok(items)
}

const HTTP_CAS_SUGGESTION: &str =
    "Fetch the full entry with 'get' (without max_body_lines; or 'orient' when body_truncated is false) first and supply its untruncated content_hash as expect_hash.";

fn has_non_empty_hash(hash: Option<&str>) -> bool {
    hash.is_some_and(|s| !s.trim().is_empty())
}

fn reject_http_force(force: bool) -> Result<(), FesError> {
    if force {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "force bypass is not allowed over HTTP RPC; supply expect_hash instead",
        )
        .with_suggestion(HTTP_CAS_SUGGESTION));
    }
    Ok(())
}

fn validate_http_patch_cas(p: &fes2_model::PatchRequest) -> Result<(), FesError> {
    reject_http_force(p.force)?;
    let destructive = p.ops.iter().any(|op| {
        matches!(
            op,
            PatchOp::ReplaceBody { .. } | PatchOp::ReplaceSection { .. }
        )
    });
    if destructive
        && !has_non_empty_hash(p.expect_hash.as_deref())
        && !has_non_empty_hash(p.expect_body_hash.as_deref())
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "HTTP RPC 'patch' with replace_body or replace_section requires expect_hash (or expect_body_hash)",
        )
        .with_suggestion(HTTP_CAS_SUGGESTION));
    }
    Ok(())
}

fn validate_http_whole_file_cas(
    verb: &str,
    expect_hash: Option<&str>,
    force: bool,
) -> Result<(), FesError> {
    reject_http_force(force)?;
    if !has_non_empty_hash(expect_hash) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("HTTP RPC '{verb}' requires expect_hash CAS precondition"),
        )
        .with_suggestion(HTTP_CAS_SUGGESTION));
    }
    Ok(())
}

fn validate_http_destructive_cas(req: &Request) -> Result<(), FesError> {
    match req {
        Request::Patch(p) => validate_http_patch_cas(p),
        Request::Move(m) => validate_http_whole_file_cas("move", m.expect_hash.as_deref(), m.force),
        Request::Delete(d) => {
            validate_http_whole_file_cas("delete", d.expect_hash.as_deref(), d.force)
        }
        Request::Init(_)
        | Request::Feedback(_)
        | Request::Migrate(_)
        | Request::CacheGc(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::Claims(_)
        | Request::Changes(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Sync { .. }
        | Request::Health => Ok(()),
    }
}

pub(crate) fn handle_mcp_http(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    if !is_json_content_type(&req.headers) {
        write_unsupported_media_type(stream, origin);
        return;
    }
    let version = req.headers.get("mcp-protocol-version");
    if let Some(err) = unsupported_version_error(version.map(String::as_str)) {
        write_json_response(stream, 400, "Bad Request", &err, None, origin);
        return;
    }
    let Ok(raw) = std::str::from_utf8(&req.body) else {
        write_json_response(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "MCP request body must be UTF-8 JSON" }),
            None,
            origin,
        );
        return;
    };
    let dispatched = handle_mcp_message_with(&state.cwd, raw, |req| {
        state.execute_and_broadcast(principal, req)
    });
    match dispatched.response {
        Some(val) => write_json_response(stream, 200, "OK", &val, None, origin),
        None => {
            let mut hdr = String::from("HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n");
            append_cors_headers(&mut hdr, origin);
            hdr.push_str("Connection: close\r\n\r\n");
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.flush();
        }
    }
}
