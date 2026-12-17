use crate::daemon::DaemonState;
use crate::daemon_auth::{
    extract_header_token, is_allowed_origin, is_json_content_type, is_loopback_authority,
    parse_http_headers, DaemonAuthStore, SESSION_TTL_SECS,
};
use crate::mcp::handle_mcp_message;
use fes2_model::{ErrorCode, FesError, Principal, Request, RpcEnvelope};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

struct HttpRequest {
    method: String,
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

enum HttpStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl HttpStream {
    fn set_read_timeout(&self, dur: Option<Duration>) {
        match self {
            Self::Tcp(s) => {
                let _ = s.set_read_timeout(dur);
            }
            #[cfg(unix)]
            Self::Unix(s) => {
                let _ = s.set_read_timeout(dur);
            }
        }
    }

    fn set_write_timeout(&self, dur: Option<Duration>) {
        match self {
            Self::Tcp(s) => {
                let _ = s.set_write_timeout(dur);
            }
            #[cfg(unix)]
            Self::Unix(s) => {
                let _ = s.set_write_timeout(dur);
            }
        }
    }
}

impl Read for HttpStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.read(buf),
        }
    }
}

impl Write for HttpStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            #[cfg(unix)]
            Self::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            #[cfg(unix)]
            Self::Unix(s) => s.flush(),
        }
    }
}

pub(crate) fn handle_http_connection(stream: TcpStream, state: Arc<DaemonState>) {
    handle_http_io(HttpStream::Tcp(stream), state);
}

#[cfg(unix)]
pub(crate) fn handle_unix_http_connection(stream: UnixStream, state: Arc<DaemonState>) {
    handle_http_io(HttpStream::Unix(stream), state);
}

fn handle_http_io(mut stream: HttpStream, state: Arc<DaemonState>) {
    stream.set_read_timeout(Some(Duration::from_secs(10)));
    stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = match read_http_request(&mut stream) {
        Ok(r) => r,
        Err((status, reason, msg)) => {
            write_json_response(&mut stream, status, reason, &json!({ "error": msg }), None);
            return;
        }
    };

    let allowed_origins = state
        .allowed_origins
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    if let Err(msg) = check_loopback_guards(&req.headers, state.http_addr, &allowed_origins) {
        write_json_response(
            &mut stream,
            403,
            "Forbidden",
            &json!({ "error": msg }),
            None,
        );
        return;
    }

    if req.path == "/auth/session" {
        if req.method == "POST" {
            handle_auth_session(&mut stream, &req, &state);
        } else {
            let msg = format!(
                "{} /auth/session is not allowed; use POST /auth/session with Authorization header or JSON body",
                req.method
            );
            write_method_not_allowed(&mut stream, "POST", &msg);
        }
        return;
    }

    // Authenticate before route matching / 404 fallback so unauthenticated callers cannot probe route topology.
    let Some(principal) = authenticate_request(&req, &state.auth) else {
        write_unauthorized(&mut stream);
        return;
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/v2") => handle_api_discovery(&mut stream),
        ("GET", "/api/v2/health") => {
            let env = match state.execute_and_broadcast(&principal, Request::Health) {
                Ok(out) => RpcEnvelope::success(out),
                Err(err) => RpcEnvelope::failure(err),
            };
            write_rpc_envelope(&mut stream, &env);
        }
        ("POST", "/api/v2/rpc") => handle_rpc(&mut stream, &req, &state, &principal),
        ("GET", "/api/v2/events") => handle_sse(&mut stream, &req, &state, principal),
        ("POST", "/mcp") => handle_mcp_http(&mut stream, &req, &state, &principal),
        _ => write_json_response(
            &mut stream,
            404,
            "Not Found",
            &json!({ "error": format!("unknown route {} {}", req.method, req.path) }),
            None,
        ),
    }
}

fn handle_api_discovery(stream: &mut HttpStream) {
    write_json_response(
        stream,
        200,
        "OK",
        &json!({
            "ok": true,
            "api_version": "v2",
            "routes": [
                { "method": "POST", "path": "/auth/session", "auth": "bearer_or_json_body" },
                { "method": "GET", "path": "/api/v2", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2/health", "auth": "bearer_or_cookie" },
                { "method": "POST", "path": "/api/v2/rpc", "auth": "bearer_or_cookie" },
                { "method": "GET", "path": "/api/v2/events", "auth": "bearer_or_cookie", "query": ["kb"] },
                { "method": "POST", "path": "/mcp", "auth": "bearer_or_cookie" }
            ],
            "sse_kb_filter": "?kb=<name>",
            "mcp_endpoint": "/mcp",
            "rpc_ops": {
                "orient": { "params": { "kb": "optional", "profile": "optional", "id": "optional", "budget_words": "optional", "claim_worker": "optional", "claim_durable": false, "cold_copy": false, "from_index": false } },
                "schema": { "params": { "kb": "optional" } },
                "query": { "params": { "text": "optional", "mode": "lexical|semantic|hybrid", "rerank": false, "entry_type": "optional", "where_clauses": "optional (WhereClause {target, op, value} | expr)", "sort": "optional", "group_by": "optional", "limit": 25 } },
                "sync": { "params": { "kb": "optional", "embed": false } },
                "get": { "params": { "id": "required", "kb": "optional", "include_fields": true, "from_index": false } },
                "create": { "params": { "title": "required", "entry_type": "note", "kb": "optional", "tags": [], "fields": {}, "body": "" } },
                "patch": { "params": { "id": "required", "ops": "required[]", "expect_hash": "optional", "reason": "optional", "dry_run": false } },
                "meta_append": { "params": { "id": "required", "kind": "required", "note": "required", "target": "entry", "supersedes": "optional" } },
                "meta_list": { "params": { "id": "required", "kind": "optional" } },
                "queue_board": { "params": { "kb": "optional" } },
                "queue_ready": { "params": { "kb": "optional", "limit": 25 } },
                "queue_check_ready": { "params": { "id": "required", "kb": "optional" } },
                "queue_review_queue": { "params": { "kb": "optional", "limit": 25 } },
                "queue_oldest": { "params": { "kb": "optional", "limit": 25 } },
                "queue_retest_due": { "params": { "kb": "optional", "undated": false, "limit": 25 } },
                "queue_asks": { "params": { "kb": "optional", "for": "optional", "kind": "optional", "limit": 25 } },
                "queue_pull_next": { "params": { "kb": "optional", "worker_id": "optional", "run_id": "optional", "ttl_secs": 1800, "durable": false } },
                "queue_claim": { "params": { "id": "required", "worker_id": "required", "ttl_secs": 1800, "durable": false } },
                "queue_heartbeat": { "params": { "id": "required", "worker_id": "required", "ttl_secs": 1800 } },
                "queue_release": { "params": { "id": "required", "worker_id": "optional", "force": false } },
                "queue_submit": { "params": { "id": "required", "worker_id": "optional", "note": "optional", "expect_hash": "optional", "force": false } },
                "queue_review": { "params": { "id": "required", "verdict": "approved|changes_requested", "reviewer": "optional", "reason": "optional", "expect_hash": "optional" } },
                "queue_park": { "params": { "id": "required", "worker_id": "optional", "awaiting": "required", "retest_after": "optional", "expect_hash": "optional", "force": false } },
                "queue_absorb": { "params": { "id": "required", "note": "required", "worker_id": "optional" } },
                "queue_transition": { "params": { "id": "required", "to_status": "required", "worker_id": "optional", "reason": "optional", "release_lease": true, "force": false } },
                "lint": { "params": { "kb": "optional", "rules": [], "min_severity": "optional", "limit": "optional", "permissive": false, "summary": false } },
                "commit": { "params": { "ids": "required[]", "message": "required", "dry_run": false } },
                "health": { "params": {} }
            }
        }),
        None,
    );
}

fn handle_auth_session(stream: &mut HttpStream, req: &HttpRequest, state: &DaemonState) {
    if req.query.contains_key("token") {
        write_json_response(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "token query parameter is forbidden; use Authorization: Bearer header or JSON body" }),
            None,
        );
        return;
    }
    let body_token = if extract_header_token(&req.headers).is_none() && !req.body.is_empty() {
        if !is_json_content_type(&req.headers) {
            write_unsupported_media_type(stream);
            return;
        }
        serde_json::from_slice::<Value>(&req.body)
            .ok()
            .and_then(|v| v.get("token").and_then(Value::as_str).map(str::to_owned))
    } else {
        None
    };
    let supplied = extract_header_token(&req.headers).or(body_token.as_deref());
    let Some(tok) = supplied else {
        write_bearer_unauthorized(stream);
        return;
    };
    let Some(principal) = state.auth.verify_bearer(tok) else {
        write_bearer_unauthorized(stream);
        return;
    };
    let session_id = match state.auth.mint_session(principal) {
        Ok(sid) => sid,
        Err(err) => {
            write_json_response(
                stream,
                500,
                "Internal Server Error",
                &json!({ "error": format!("failed minting ephemeral session: {}", err.message) }),
                None,
            );
            return;
        }
    };
    let cookie = format!(
        "fes2_session={session_id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL_SECS}"
    );
    write_json_response(
        stream,
        200,
        "OK",
        &json!({ "ok": true, "expires_in_secs": SESSION_TTL_SECS }),
        Some(&cookie),
    );
}

fn handle_rpc(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
) {
    if !is_json_content_type(&req.headers) {
        write_unsupported_media_type(stream);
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
            );
            return;
        }
    };
    let env = match state.execute_and_broadcast(principal, parsed) {
        Ok(out) => RpcEnvelope::success(out),
        Err(err) => RpcEnvelope::failure(err),
    };
    write_rpc_envelope(stream, &env);
}

fn handle_mcp_http(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
) {
    if !is_json_content_type(&req.headers) {
        write_unsupported_media_type(stream);
        return;
    }
    let Ok(raw) = std::str::from_utf8(&req.body) else {
        write_json_response(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "MCP request body must be UTF-8 JSON" }),
            None,
        );
        return;
    };
    let dispatched = {
        let Ok(mut session) = state.session.lock() else {
            write_json_response(
                stream,
                500,
                "Internal Server Error",
                &json!({ "error": "daemon session lock poisoned" }),
                None,
            );
            return;
        };
        handle_mcp_message(&mut session, &state.cwd, principal, raw)
    };
    if let Some((evt_name, evt_kb, payload)) = dispatched.event {
        state.broadcast(evt_name, evt_kb, payload);
    }
    match dispatched.response {
        Some(val) => write_json_response(stream, 200, "OK", &val, None),
        None => {
            let hdr = "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.flush();
        }
    }
}

fn handle_sse(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: Principal,
) {
    let kb_filter = req
        .query
        .get("kb")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let rx = state.subscribe(principal, kb_filter.clone());
    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n: connected\n\n";
    if stream.write_all(headers.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }
    stream.set_write_timeout(Some(Duration::from_secs(2)));
    while !state.is_shutting_down() {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(evt) => {
                if let Some(expected_kb) = &kb_filter {
                    if evt.kb.as_deref() != Some(expected_kb.as_str()) {
                        continue;
                    }
                }
                let frame = format!("event: {}\ndata: {}\n\n", evt.name, evt.data_json);
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn read_http_request(stream: &mut HttpStream) -> Result<HttpRequest, (u16, &'static str, String)> {
    let mut reader = BufReader::new(stream);
    let mut lines = Vec::new();
    let mut header_bytes = 0usize;
    loop {
        let mut line = String::new();
        let remaining = (MAX_HEADER_BYTES + 1).saturating_sub(header_bytes) as u64;
        let n = reader
            .by_ref()
            .take(remaining)
            .read_line(&mut line)
            .map_err(|e| (400, "Bad Request", format!("HTTP read error: {e}")))?;
        if n == 0 {
            return Err((
                400,
                "Bad Request",
                "unexpected EOF in HTTP headers".to_owned(),
            ));
        }
        header_bytes += n;
        if header_bytes > MAX_HEADER_BYTES {
            return Err((
                431,
                "Request Header Fields Too Large",
                "HTTP headers exceed 16 KiB limit".to_owned(),
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        lines.push(trimmed.to_owned());
    }
    let request_line = lines
        .first()
        .ok_or_else(|| (400, "Bad Request", "missing HTTP request line".to_owned()))?;
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| (400, "Bad Request", "missing HTTP method".to_owned()))?
        .to_ascii_uppercase();
    let raw_target = parts
        .next()
        .ok_or_else(|| (400, "Bad Request", "missing HTTP target".to_owned()))?;
    let (path, query) = split_query(raw_target);

    let headers = parse_http_headers(&lines[1..])?;
    let content_len = match headers.get("content-length") {
        None => 0usize,
        Some(raw) => raw.parse::<usize>().map_err(|_| {
            (
                400,
                "Bad Request",
                format!("invalid Content-Length '{raw}'"),
            )
        })?,
    };
    if content_len > MAX_BODY_BYTES {
        return Err((
            413,
            "Payload Too Large",
            "HTTP body exceeds 4 MiB limit".to_owned(),
        ));
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|e| (400, "Bad Request", format!("incomplete HTTP body: {e}")))?;
    }
    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn split_query(raw_target: &str) -> (String, BTreeMap<String, String>) {
    let mut query = BTreeMap::new();
    let Some((path, qs)) = raw_target.split_once('?') else {
        return (raw_target.to_owned(), query);
    };
    for pair in qs.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            query.insert(k.to_owned(), v.to_owned());
        }
    }
    (path.to_owned(), query)
}

fn check_loopback_guards(
    headers: &BTreeMap<String, String>,
    bound_addr: SocketAddr,
    allowed_origins: &[String],
) -> Result<(), String> {
    let Some(host) = headers.get("host") else {
        return Err("missing Host header (DNS-rebinding protection)".to_owned());
    };
    if !is_loopback_authority(host) {
        return Err(format!("non-loopback Host '{host}' rejected"));
    }
    if let Some(origin) = headers.get("origin") {
        if !is_allowed_origin(origin, bound_addr, allowed_origins) {
            return Err(format!(
                "unpermitted Origin '{origin}' rejected (expected 'http://{bound_addr}')"
            ));
        }
    }
    Ok(())
}

fn authenticate_request(req: &HttpRequest, auth: &DaemonAuthStore) -> Option<Principal> {
    if let Some(tok) = extract_header_token(&req.headers) {
        if let Some(principal) = auth.verify_bearer(tok) {
            return Some(principal);
        }
    }
    if let Some(cookie_hdr) = req.headers.get("cookie") {
        for part in cookie_hdr.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k.trim() == "fes2_session" {
                    if let Some(principal) = auth.verify_session(v.trim()) {
                        return Some(principal);
                    }
                }
            }
        }
    }
    None
}

fn write_bearer_unauthorized(stream: &mut HttpStream) {
    write_json_response(
        stream,
        401,
        "Unauthorized",
        &json!({ "error": "missing or invalid bearer token" }),
        None,
    );
}

fn write_unauthorized(stream: &mut HttpStream) {
    write_json_response(
        stream,
        401,
        "Unauthorized",
        &json!({ "error": "missing or invalid bearer token / session cookie" }),
        None,
    );
}

fn write_unsupported_media_type(stream: &mut HttpStream) {
    write_json_response(
        stream,
        415,
        "Unsupported Media Type",
        &json!({ "error": "Content-Type must be application/json" }),
        None,
    );
}

fn write_method_not_allowed(stream: &mut HttpStream, allow: &str, msg: &str) {
    let body = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_else(|_| b"{}".to_vec());
    let hdr = format!(
        "HTTP/1.1 405 Method Not Allowed\r\nAllow: {allow}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn write_rpc_envelope(stream: &mut HttpStream, env: &RpcEnvelope) {
    let val = serde_json::to_value(env).unwrap_or(Value::Null);
    write_json_response(stream, 200, "OK", &val, None);
}

fn write_json_response(
    stream: &mut HttpStream,
    status: u16,
    reason: &str,
    body_val: &Value,
    set_cookie: Option<&str>,
) {
    let body = serde_json::to_vec(body_val).unwrap_or_else(|_| b"{}".to_vec());
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(cookie) = set_cookie {
        hdr.push_str(&format!("Set-Cookie: {cookie}\r\n"));
    }
    hdr.push_str("\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}
