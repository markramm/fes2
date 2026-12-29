//! The MCP server: a fixed set of tools over stdio or HTTP, each a thin wrapper around one engine
//! request.

pub(crate) mod args;
pub(crate) mod errors;
pub(crate) mod queue_tools;
pub(crate) mod read_builders;
pub(crate) mod schemas;
pub(crate) mod summary;
pub(crate) mod summary_detail;
pub mod tools;
pub(crate) mod write_schemas;
pub(crate) mod write_tools;

use crate::daemon::{event_for_request, DaemonEvent};
use crate::mcp::errors::sanitize_mcp_error;
use crate::mcp::schemas::{
    is_known_mcp_tool, is_read_only_mcp_tool, read_only_tool_definitions, tool_definitions,
};
use crate::mcp::summary::summarize_outcome_for_mcp_for_request;
use crate::mcp::tools::build_mcp_request;
use fes2_engine::{Engine, EngineSession};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpServerMode {
    #[default]
    ReadWrite,
    ReadOnly,
}

pub struct McpDispatchResult {
    pub response: Option<Value>,
    pub event: Option<DaemonEvent>,
}

pub fn handle_mcp_message(
    session: &mut EngineSession,
    cwd: &Path,
    principal: &Principal,
    raw: &str,
) -> McpDispatchResult {
    handle_mcp_message_in_mode(session, cwd, principal, raw, McpServerMode::ReadWrite)
}

pub fn handle_mcp_message_in_mode(
    session: &mut EngineSession,
    cwd: &Path,
    principal: &Principal,
    raw: &str,
    mode: McpServerMode,
) -> McpDispatchResult {
    handle_mcp_message_with_mode(cwd, raw, mode, |req| {
        session.sync_for_request(principal, &req)?;
        session.execute_as(principal, req)
    })
}

pub fn handle_mcp_message_with<F>(cwd: &Path, raw: &str, exec: F) -> McpDispatchResult
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    handle_mcp_message_with_mode(cwd, raw, McpServerMode::ReadWrite, exec)
}

pub fn handle_mcp_message_with_mode<F>(
    cwd: &Path,
    raw: &str,
    mode: McpServerMode,
    exec: F,
) -> McpDispatchResult
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(err) => {
            return McpDispatchResult {
                response: Some(json_rpc_error(
                    Value::Null,
                    -32700,
                    format!("Parse error: {err}"),
                )),
                event: None,
            }
        }
    };

    let id = req.get("id").cloned();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    if id.is_none() || method.starts_with("notifications/") {
        return McpDispatchResult {
            response: None,
            event: None,
        };
    }
    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => McpDispatchResult {
            response: Some(json_rpc_ok(
                req_id,
                json!({
                    "protocolVersion": fes2_model::MCP_PROTOCOL_VERSION,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": {
                        "name": "fes2",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )),
            event: None,
        },
        "ping" => McpDispatchResult {
            response: Some(json_rpc_ok(req_id, json!({}))),
            event: None,
        },
        "tools/list" => {
            let tools = match mode {
                McpServerMode::ReadWrite => tool_definitions(),
                McpServerMode::ReadOnly => read_only_tool_definitions(),
            };
            McpDispatchResult {
                response: Some(json_rpc_ok(req_id, json!({ "tools": tools }))),
                event: None,
            }
        }
        "tools/call" => dispatch_tool_call_with(cwd, req_id, &params, mode, exec),
        _ => McpDispatchResult {
            response: Some(json_rpc_error(
                req_id,
                -32601,
                format!("Method not found: {method}"),
            )),
            event: None,
        },
    }
}

fn dispatch_tool_call_with<F>(
    cwd: &Path,
    req_id: Value,
    params: &Value,
    mode: McpServerMode,
    mut exec: F,
) -> McpDispatchResult
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return McpDispatchResult {
            response: Some(json_rpc_error(
                req_id,
                -32602,
                "tools/call missing required string 'name'".to_owned(),
            )),
            event: None,
        };
    };
    let args = params.get("arguments").cloned().unwrap_or(Value::Null);
    let outcome_res = if mode == McpServerMode::ReadOnly && !is_read_only_mcp_tool(name) {
        if is_known_mcp_tool(name) {
            Err(FesError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "MCP server is running in --read-only mode; write tool '{name}' is disabled"
                ),
            ))
        } else {
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown MCP tool '{name}'"),
            ))
        }
    } else {
        build_mcp_request(name, &args, cwd).and_then(|req| match exec(req.clone()) {
            Ok(out) => Ok((req, out, Vec::new())),
            Err(err) => retry_batch_get_per_item(req, err, &mut exec),
        })
    };

    match outcome_res {
        Ok((req_done, outcome, skipped)) => {
            let event = event_for_request(&req_done, &outcome);
            let mut text = summarize_outcome_for_mcp_for_request(&req_done, &outcome);
            let mut structured =
                crate::render::json::outcome_to_json_value_for_request(&req_done, &outcome);
            strip_redundant_outline_spans(&req_done, &mut structured);
            if structured.is_array() {
                // MCP requires `structuredContent` to be an object; clients reject a bare array.
                structured = json!({ "entries": structured });
            }
            if !skipped.is_empty() {
                for s in &skipped {
                    text.push_str(&format!("\nskipped {}: {}", s.id, s.error));
                }
                structured["skipped"] = json!(skipped);
            }
            // A lint that read nothing fails, as on the CLI, but still returns its report.
            let failure = if let Outcome::Lint(lint) = &outcome {
                lint.nothing_readable_error()
            } else {
                None
            };
            let is_error = failure.is_some();
            if let Some(err) = failure {
                text = error_text(&sanitize_mcp_error(err));
            }
            McpDispatchResult {
                response: Some(json_rpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": structured,
                        "isError": is_error
                    }),
                )),
                event,
            }
        }
        Err(err) => {
            let clean_err = sanitize_mcp_error(err);
            McpDispatchResult {
                response: Some(json_rpc_ok(
                    req_id,
                    json!({
                        "content": [{
                            "type": "text",
                            "text": error_text(&clean_err)
                        }],
                        "isError": true
                    }),
                )),
                event: None,
            }
        }
    }
}

/// The text of every failed tool call: the error as one JSON document.
fn error_text(err: &FesError) -> String {
    serde_json::to_string_pretty(err).unwrap_or_else(|_| err.to_string())
}

/// One requested ID that a batch `kb_get` could not resolve.
#[derive(serde::Serialize)]
struct SkippedGet {
    id: String,
    error: FesError,
}

/// Re-reads a failed batch `kb_get` item by item so one missing or ambiguous ID does not discard
/// the entries that do resolve (parity with CLI batch `get`). Any other failure, a non-batch
/// request, or a batch where nothing resolves keeps the original error.
fn retry_batch_get_per_item<F>(
    req: Request,
    first_err: FesError,
    exec: &mut F,
) -> Result<(Request, Outcome, Vec<SkippedGet>), FesError>
where
    F: FnMut(Request) -> Result<Outcome, FesError>,
{
    let is_lookup_miss =
        |e: &FesError| matches!(e.code, ErrorCode::NotFound | ErrorCode::Ambiguous);
    let Request::GetMany(items) = req else {
        return Err(first_err);
    };
    if !is_lookup_miss(&first_err) {
        return Err(first_err);
    }
    let (mut found, mut entries, mut skipped) = (Vec::new(), Vec::new(), Vec::new());
    for item in items {
        match exec(Request::Get(item.clone())) {
            Ok(Outcome::Entry(entry)) => {
                entries.push(*entry);
                found.push(item);
            }
            Ok(_) => return Err(first_err),
            Err(err) if is_lookup_miss(&err) => skipped.push(SkippedGet {
                id: item.id,
                error: sanitize_mcp_error(err),
            }),
            Err(err) => return Err(err),
        }
    }
    if entries.is_empty() {
        return Err(first_err);
    }
    Ok((Request::GetMany(found), Outcome::Entries(entries), skipped))
}

/// `kb_get(outline=true)` already returns the heading/^block structure in `outline`;
/// the flat `spans` array would repeat the same line ranges, so it is dropped from
/// the MCP payload (CLI/HTTP JSON keep it).
fn strip_redundant_outline_spans(req: &Request, structured: &mut Value) {
    let outline = if let Request::Get(g) = req {
        g.outline
    } else if let Request::GetMany(gs) = req {
        gs.iter().any(|g| g.outline)
    } else {
        false
    };
    if !outline {
        return;
    }
    let strip = |entry: &mut Value| {
        if let Some(obj) = entry.as_object_mut() {
            obj.remove("spans");
        }
    };
    if let Some(entries) = structured.as_array_mut() {
        entries.iter_mut().for_each(strip);
    } else {
        strip(structured);
    }
}

pub fn env_mcp_read_only() -> bool {
    std::env::var("FES2_MCP_READ_ONLY")
        .ok()
        .map(|v| {
            let t = v.trim();
            t == "1" || t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("yes")
        })
        .unwrap_or(false)
}

pub fn run_mcp_stdio(cwd: &Path, actor: &str, read_only: bool) -> i32 {
    let mode = if read_only {
        McpServerMode::ReadOnly
    } else {
        McpServerMode::ReadWrite
    };
    let engine = Engine::new(cwd);
    let mut session = match engine.open_session() {
        Ok(s) => s,
        Err(err) => {
            let text = serde_json::to_string(&err).unwrap_or_else(|_| err.to_string());
            eprintln!("{text}");
            return err.code.exit_category().exit_code();
        }
    };
    let principal = Principal::local(actor);
    let stdin = std::io::stdin();
    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(err) => {
                let fe = FesError::new(ErrorCode::IoError, format!("MCP stdin read error: {err}"));
                eprintln!("{fe}");
                return 3;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let dispatched = handle_mcp_message_in_mode(&mut session, cwd, &principal, trimmed, mode);
        if let Some(resp) = dispatched.response {
            let serialized = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_owned());
            if !crate::write_stdout_line(&serialized) {
                return 0;
            }
        }
    }
    0
}

fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn json_rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}
