use crate::daemon::{event_for_request, DaemonEvent};
use crate::mcp_schemas::tool_definitions;
use crate::mcp_summary::summarize_outcome_for_mcp_for_request;
use crate::mcp_tools::build_mcp_request;
use fes2_engine::{Engine, EngineSession};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;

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
    handle_mcp_message_with(cwd, raw, |req| {
        session.sync_for_request(principal, &req)?;
        session.execute_as(principal, req)
    })
}

pub fn handle_mcp_message_with<F>(cwd: &Path, raw: &str, exec: F) -> McpDispatchResult
where
    F: FnOnce(Request) -> Result<Outcome, FesError>,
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
        "tools/list" => McpDispatchResult {
            response: Some(json_rpc_ok(req_id, json!({ "tools": tool_definitions() }))),
            event: None,
        },
        "tools/call" => dispatch_tool_call_with(cwd, req_id, &params, exec),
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
    exec: F,
) -> McpDispatchResult
where
    F: FnOnce(Request) -> Result<Outcome, FesError>,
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
    let outcome_res = build_mcp_request(name, &args, cwd).and_then(|req| {
        let req_clone = req.clone();
        let out = exec(req)?;
        Ok((req_clone, out))
    });

    match outcome_res {
        Ok((req_done, outcome)) => {
            let event = event_for_request(&req_done, &outcome);
            let text = summarize_outcome_for_mcp_for_request(&req_done, &outcome);
            let structured =
                crate::render_json::outcome_to_json_value_for_request(&req_done, &outcome);
            McpDispatchResult {
                response: Some(json_rpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": text }],
                        "structuredContent": structured,
                        "isError": false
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
                            "text": serde_json::to_string_pretty(&clean_err)
                                .unwrap_or_else(|_| clean_err.to_string())
                        }],
                        "isError": true
                    }),
                )),
                event: None,
            }
        }
    }
}

fn sanitize_mcp_error(mut err: FesError) -> FesError {
    err.message = clean_cli_flags(&err.message);
    if let Some(sug) = err.suggestion().map(clean_cli_flags) {
        err = err.with_suggestion(sug);
    }
    err
}

fn clean_cli_flags(raw: &str) -> String {
    raw.replace(
        "specify a selector ('^block-id', '#heading', --heading <heading>, or --block <^id>)",
        "specify 'heading' or 'block' argument",
    )
    .replace(
        "disambiguate with -k <kb> or ",
        "disambiguate with the 'kb' argument or ",
    )
    .replace(
        "specify one with -k <kb>",
        "specify one with the 'kb' argument",
    )
    .replace("-k <kb>", "'kb' argument")
    .replace("--heading", "'heading'")
    .replace("--block", "'block'")
    .replace("fes2 get", "kb_get")
    .replace("fes get", "kb_get")
    .replace("fes orient", "kb_orient")
    .replace("fes2 migrate", "migration")
    .replace(", or pass --force on the CLI.", ".")
    .replace(" (or --force on the CLI).", ".")
    .replace("--expect-hash <hash>", "'expect_hash'")
    .replace("--expect-body-hash <body_hash>", "'expect_body_hash'")
    .replace("--expect-frontmatter-hash", "'expect_frontmatter_hash'")
    .replace("--expect-body-hash", "'expect_body_hash'")
    .replace("--expect-hash", "'expect_hash'")
    .replace(
        "Pass --source-tier 1A|1B|2 with --source <primary-ref>.",
        "Pass 'source_tier' ('1A'|'1B'|'2') with 'source_ref'.",
    )
    .replace(
        "fes meta log <id> --kind work-log --note \"...\"",
        "kb_meta_append(kind='work_log', note='...')",
    )
    .replace(
        "fes meta log <id> --kind review",
        "kb_meta_append(kind='review')",
    )
    .replace(
        "fes meta log --kind review",
        "kb_meta_append(kind='review')",
    )
    .replace(
        "fes meta sweep <id> --from-proviso <path|->",
        "kb_meta_append(kind='sweep', from_proviso={...})",
    )
    .replace("--from-proviso <path|->", "'from_proviso'")
    .replace("--from-proviso", "'from_proviso'")
    .replace("--source-tier", "'source_tier'")
    .replace("--source-hash", "'source_hash'")
    .replace("--layer-hash", "'layer_hash'")
    .replace("--source <primary-ref>", "'source_ref'")
    .replace("--source <external-ref>", "'source_ref'")
    .replace("--source <ref>", "'source_ref'")
    .replace("--source", "'source_ref'")
    .replace("--as-of", "'as_of'")
    .replace("--supersedes", "'supersedes'")
    .replace("--from-index", "'from_index'")
    .replace("--note <text>", "'note'")
    .replace("--note", "'note'")
    .replace("-m <MESSAGE>", "'message'")
    .replace("fes sync", "queue_act(action='sync')")
    .replace(" --force`", "` with force=true")
    .replace("`fes queue release ", "`queue_act(action='release') for ")
    .replace("fes queue release", "queue_act(action='release')")
    .replace("`--worker ", "`worker=")
    .replace("--worker", "'worker'")
    .replace("`--force`", "`force=true`")
    .replace("--max-lines", "'max_body_lines'")
    .replace(
        "orient --durable requires --claim <worker>",
        "kb_orient with 'durable=true' requires 'claim_worker'",
    )
    .replace("orient --claim", "kb_orient with 'claim_worker'")
    .replace("--embed", "'embed'")
    .replace("--mode lexical", "'mode': 'lexical'")
    .replace("--rerank", "'rerank'")
}

pub fn run_mcp_stdio(cwd: &Path, actor: &str) -> i32 {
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
        let dispatched = handle_mcp_message(&mut session, cwd, &principal, trimmed);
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

#[cfg(test)]
mod tests {
    use super::clean_cli_flags;

    #[test]
    fn clean_cli_flags_scrubs_lease_and_truncation_cli_leaks() {
        let lease = clean_cli_flags(
            "Active lease is held by 'alice'. Pass `--worker alice` to renew as that worker, wait for expiry, or run `fes queue release kb:t1 --force` to take over.",
        );
        assert!(!lease.contains("--worker"), "{lease}");
        assert!(!lease.contains("fes queue release"), "{lease}");
        assert!(!lease.contains("--force"), "{lease}");
        assert!(lease.contains("worker=alice"), "{lease}");
        assert!(lease.contains("queue_act(action='release')"), "{lease}");

        let trunc = clean_cli_flags(
            "Re-read the full entry with 'fes get kb:t1' (without --max-lines) to obtain an untruncated content_hash.",
        );
        assert!(!trunc.contains("--max-lines"), "{trunc}");
        assert!(!trunc.contains("fes get"), "{trunc}");
        assert!(trunc.contains("kb_get"), "{trunc}");
        assert!(trunc.contains("'max_body_lines'"), "{trunc}");
    }
}
