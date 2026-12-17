//! HTTP RPC (`POST /api/v2/rpc`), ordered batch RPC (`POST /api/v2/rpc/batch`), and HTTP MCP (`POST /mcp`).

use crate::daemon::DaemonState;
use crate::daemon_auth::is_json_content_type;
use crate::daemon_http_cors::append_cors_headers;
use crate::daemon_http_wire::{
    write_json_response, write_rpc_envelope, write_unsupported_media_type, HttpRequest, HttpStream,
};
use crate::mcp::handle_mcp_message_with;
use fes2_model::{ErrorCode, FesError, Principal, Request, RpcEnvelope};
use serde_json::{json, Value};
use std::io::Write;

pub(crate) const MAX_HTTP_RPC_BATCH_LEN: usize = 64;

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
    let env = match state.execute_and_broadcast(principal, parsed) {
        Ok(out) => RpcEnvelope::success(out),
        Err(err) => RpcEnvelope::failure(err),
    };
    write_rpc_envelope(stream, &env, origin);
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
        let env = match serde_json::from_value::<Request>(item) {
            Ok(parsed) => match state.execute_and_broadcast(principal, parsed) {
                Ok(out) => RpcEnvelope::success(out),
                Err(err) => RpcEnvelope::failure(err),
            },
            Err(err) => RpcEnvelope::failure(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid Request JSON at batch index {idx}: {err}"),
            )),
        };
        results.push(env);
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
