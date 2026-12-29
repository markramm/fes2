//! A connection to the daemon's Unix socket. The client sends one JSON object per line and gets
//! one back per line, in order, for as long as it keeps the connection open.
//!
//! A line is either a request (`{"cwd", "request", "principal"?, "id"?}`), answered with an
//! `RpcEnvelope` that carries the same `id`, or a subscription (`{"subscribe": {"kb"?,
//! "since_seq"?}}`), after which the connection carries only events, one JSON object per line.
//! The socket is owner-only, so the client's `principal` names the writer but proves nothing;
//! under policy auth every caller is `unix-local`.

use crate::daemon::event_stream::{stream_live_events, write_replay_plan, Framing};
use crate::daemon::replay::ReplayCursor;
use crate::daemon::{DaemonState, RpcWireRequest};
use fes2_model::{ErrorCode, FesError, Principal, Request, RpcEnvelope};
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// How long a connection may sit without a request before the daemon closes it. Connections share
/// the daemon's connection permits with HTTP, so an idle one must not hold its permit for long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

enum Line {
    Text(String),
    TooLong,
    Closed,
}

fn read_line(reader: &mut BufReader<UnixStream>) -> Line {
    let mut line = String::new();
    match reader
        .by_ref()
        .take((MAX_LINE_BYTES + 1) as u64)
        .read_line(&mut line)
    {
        Ok(0) | Err(_) => Line::Closed,
        Ok(n) if n > MAX_LINE_BYTES => Line::TooLong,
        Ok(_) => Line::Text(line),
    }
}

fn write_line(writer: &mut UnixStream, value: &Value) -> bool {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    writeln!(writer, "{text}").is_ok() && writer.flush().is_ok()
}

fn failure(code: ErrorCode, message: impl Into<String>) -> Value {
    serde_json::to_value(RpcEnvelope::failure(FesError::new(code, message)))
        .unwrap_or_else(|_| json!({ "ok": false }))
}

fn retryable_failure(message: &str) -> Value {
    let err = FesError::new(ErrorCode::IoError, message).with_retryable(true);
    serde_json::to_value(RpcEnvelope::failure(err)).unwrap_or_else(|_| json!({ "ok": false }))
}

pub(crate) fn handle_unix_connection(stream: UnixStream, state: Arc<DaemonState>) {
    let _ = stream.set_read_timeout(Some(IDLE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(stream);
    while !state.is_shutting_down() {
        let line = match read_line(&mut reader) {
            Line::Closed => return,
            Line::TooLong => {
                // The rest of the line is still unread, so the stream cannot be resynchronized.
                let _ = write_line(
                    &mut writer,
                    &failure(
                        ErrorCode::InvalidArgument,
                        "RPC request exceeds 4 MiB line limit",
                    ),
                );
                return;
            }
            Line::Text(line) if line.trim().is_empty() => continue,
            Line::Text(line) => line,
        };
        if state.is_shutting_down() {
            // The read may have waited out the shutdown; do not run a request against it.
            let _ = write_line(&mut writer, &retryable_failure("daemon is shutting down"));
            return;
        }
        match serde_json::from_str::<Value>(&line) {
            Ok(Value::Object(obj)) if obj.contains_key("subscribe") => {
                match Subscription::parse(obj.get("subscribe")) {
                    Ok(sub) => return stream_subscription(&mut writer, &state, sub),
                    Err(err) => {
                        if !write_line(&mut writer, &failure(ErrorCode::InvalidArgument, err)) {
                            return;
                        }
                    }
                }
            }
            _ => {
                if !write_line(&mut writer, &answer_request(&line, &state)) {
                    return;
                }
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubscription {
    #[serde(default)]
    kb: Option<String>,
    #[serde(default)]
    since_seq: Option<Value>,
}

struct Subscription {
    kb: Option<String>,
    since: Option<ReplayCursor>,
}

impl Subscription {
    fn parse(raw: Option<&Value>) -> Result<Self, String> {
        let raw = raw.cloned().unwrap_or(Value::Null);
        let raw = if raw.is_null() { json!({}) } else { raw };
        let parsed: RawSubscription =
            serde_json::from_value(raw).map_err(|e| format!("invalid subscription: {e}"))?;
        let since = match parsed.since_seq {
            None | Some(Value::Null) => None,
            Some(Value::Number(n)) => Some(
                n.as_u64()
                    .map(ReplayCursor::Seq)
                    .ok_or_else(|| format!("invalid subscription since_seq '{n}'; expected u64"))?,
            ),
            Some(Value::String(s)) => Some(
                ReplayCursor::parse_str(&s)
                    .map_err(|e| format!("invalid subscription since_seq: {e}"))?,
            ),
            Some(other) => {
                return Err(format!(
                    "invalid subscription since_seq '{other}'; expected u64 or '<epoch>:<seq>'"
                ));
            }
        };
        Ok(Self {
            kb: parsed.kb,
            since,
        })
    }
}

fn stream_subscription(writer: &mut UnixStream, state: &DaemonState, sub: Subscription) {
    let principal = if state.policy_auth {
        Principal::local("unix-local")
    } else {
        Principal::local_default()
    };
    let kb_filter = sub
        .kb
        .map(|kb| kb.trim().to_owned())
        .filter(|kb| !kb.is_empty());
    let Some(live) = state.try_subscribe_with_replay(principal, kb_filter.clone(), sub.since)
    else {
        let _ = write_line(
            writer,
            &retryable_failure("daemon subscriber limit reached; retry later"),
        );
        return;
    };
    let epoch = state.read_session.change_log_epoch().unwrap_or_default();
    let ack = if epoch.is_empty() {
        json!({ "op": "stream.subscribed" })
    } else {
        json!({ "op": "stream.subscribed", "epoch": epoch })
    };
    if !write_line(writer, &ack) {
        return;
    }
    let mut last_sent_seq = live.initial_seq;
    if !write_replay_plan(writer, Framing::JsonLines, &live.replay, &mut last_sent_seq) {
        return;
    }
    stream_live_events(
        writer,
        Framing::JsonLines,
        &live.rx,
        kb_filter.as_deref(),
        state,
        last_sent_seq,
    );
}

fn answer_request(line: &str, state: &DaemonState) -> Value {
    // Read the id first, so that even a request that fails to parse is answered with it.
    let id = serde_json::from_str::<Value>(line)
        .ok()
        .and_then(|raw| raw.get("id").cloned());
    let mut answer = match serde_json::from_str::<RpcWireRequest>(line) {
        Ok(wire) => execute_wire_request(wire, state),
        Err(err) => failure(
            ErrorCode::InvalidArgument,
            format!("invalid RPC wire request: {err}"),
        ),
    };
    if let (Some(id), Some(obj)) = (id, answer.as_object_mut()) {
        obj.insert("id".to_owned(), id);
    }
    answer
}

fn execute_wire_request(wire: RpcWireRequest, state: &DaemonState) -> Value {
    if matches!(
        wire.request,
        Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::CacheGc(_)
    ) {
        return failure(
            ErrorCode::PermissionDenied,
            "host filesystem operations ('init', 'migrate', 'feedback', 'cache_gc') are disabled over the daemon Unix socket; run locally via CLI",
        );
    }
    let other_library = wire
        .library_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|req_lib| req_lib != state.library_name);
    if other_library
        || !cwd_belongs_to_library(
            &wire.cwd,
            wire.explicit_cwd,
            wire.library_override.as_deref(),
            &state.library_name,
            &state.kb_roots,
        )
    {
        return json!({ "library_mismatch": true });
    }
    let principal = if state.policy_auth {
        Principal::local("unix-local")
    } else {
        match wire.principal {
            Some(p) => Principal::local(p.actor),
            None => Principal::local_default(),
        }
    };
    let hide_mask = crate::render::json::entry_fields_hide_mask(&wire.request);
    let env = match state.execute_and_broadcast(&principal, wire.request) {
        Ok(out) => RpcEnvelope::success(out),
        Err(err) => RpcEnvelope::failure(err),
    };
    match hide_mask {
        Some(mask) => crate::render::json::rpc_envelope_to_json_value_with_mask(&env, Some(&mask)),
        None => serde_json::to_value(&env).unwrap_or_else(|_| json!({ "ok": false })),
    }
}

fn cwd_belongs_to_library(
    cwd: &Path,
    explicit_cwd: bool,
    library_override: Option<&str>,
    library_name: &str,
    kb_roots: &[PathBuf],
) -> bool {
    if !cwd.is_absolute() {
        return false;
    }
    let Ok(cand) = std::fs::canonicalize(cwd) else {
        return false;
    };
    if !cand.is_dir() {
        return false;
    }
    // It may hold a KB of its own; the client then runs the request itself and reports that.
    if fes2_engine::is_locked_dir(&cand) {
        return false;
    }
    let Ok((resolved_name, discovered)) =
        fes2_engine::discover_library_identity(&cand, explicit_cwd, library_override)
    else {
        return false;
    };
    if let Some(name) = resolved_name {
        if name != library_name {
            return false;
        }
    }
    !discovered.is_empty() && discovered == kb_roots
}
