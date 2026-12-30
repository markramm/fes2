//! JSON-RPC around the MCP methods: single messages, batches, and protocol version negotiation.

use super::{dispatch_request, McpDispatchResult, McpServerMode};
use fes2_model::{FesError, Outcome, Request, MCP_PROTOCOL_VERSIONS};
use serde_json::{json, Value};
use std::path::Path;

const INVALID_REQUEST: i64 = -32600;

/// Most messages in one batch, the same as for `POST /api/v2/rpc/batch`.
const MAX_BATCH_LEN: usize = 64;

/// The version `initialize` answers: the one asked for if supported, else the newest. A client
/// that names none gets the oldest, which predates the rule that it must.
pub(super) fn negotiate_protocol_version(params: &Value) -> &'static str {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let Some(asked) = asked else {
        return MCP_PROTOCOL_VERSIONS[0];
    };
    MCP_PROTOCOL_VERSIONS
        .iter()
        .find(|v| **v == asked)
        .copied()
        .unwrap_or(fes2_model::MCP_PROTOCOL_VERSION)
}

/// The answer to an HTTP request whose `MCP-Protocol-Version` header names a version we do not
/// support. Its code must not be `-32022`: clients take that as a server without `initialize`.
pub(crate) fn unsupported_version_error(header: Option<&str>) -> Option<Value> {
    let asked = header.filter(|v| !MCP_PROTOCOL_VERSIONS.contains(v))?;
    Some(json_rpc_error(
        Value::Null,
        INVALID_REQUEST,
        format!(
            "Unsupported MCP-Protocol-Version '{asked}'; supported: {}",
            MCP_PROTOCOL_VERSIONS.join(", ")
        ),
    ))
}

/// Answers one parsed message or a batch of them.
pub(super) fn dispatch_payload<F>(
    cwd: &Path,
    payload: Value,
    mode: McpServerMode,
    mut exec: F,
) -> McpDispatchResult
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    let Value::Array(items) = payload else {
        return dispatch_message(cwd, &payload, mode, &mut exec);
    };
    if items.is_empty() {
        return invalid_request(Value::Null, "Invalid Request: empty batch".to_owned());
    }
    if items.len() > MAX_BATCH_LEN {
        return invalid_request(
            Value::Null,
            format!(
                "Invalid Request: batch of {} messages exceeds the limit of {MAX_BATCH_LEN}; none was run",
                items.len()
            ),
        );
    }
    let replies: Vec<Value> = items
        .iter()
        .filter_map(|item| {
            if item.get("method").and_then(Value::as_str) == Some("initialize") {
                let id = item.get("id").cloned()?;
                let msg = "Invalid Request: initialize cannot be part of a batch".to_owned();
                return invalid_request(id, msg).response;
            }
            dispatch_message(cwd, item, mode, &mut exec).response
        })
        .collect();
    McpDispatchResult {
        response: (!replies.is_empty()).then_some(Value::Array(replies)),
        event: None,
    }
}

fn dispatch_message<F>(
    cwd: &Path,
    msg: &Value,
    mode: McpServerMode,
    exec: &mut F,
) -> McpDispatchResult
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        if msg.get("result").is_some() || msg.get("error").is_some() {
            // A client's response. We send no requests, so nothing waits for it.
            return no_reply();
        }
        return invalid_request(
            id.unwrap_or(Value::Null),
            "Invalid Request: not a JSON-RPC message with a string 'method'".to_owned(),
        );
    };
    match id {
        Some(id) if !method.starts_with("notifications/") => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            dispatch_request(cwd, id, method, &params, mode, exec)
        }
        _ => no_reply(),
    }
}

fn no_reply() -> McpDispatchResult {
    McpDispatchResult {
        response: None,
        event: None,
    }
}

fn invalid_request(id: Value, message: String) -> McpDispatchResult {
    McpDispatchResult {
        response: Some(json_rpc_error(id, INVALID_REQUEST, message)),
        event: None,
    }
}

pub(super) fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

pub(super) fn json_rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
