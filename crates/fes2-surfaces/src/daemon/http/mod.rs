//! The daemon's HTTP side: routing, authentication, the RPC endpoint, events, static assets and
//! the inspector page.

pub(crate) mod assets;
pub(crate) mod assets_fs;
pub mod cors;
pub(crate) mod discovery;
pub(crate) mod inspector;
pub(crate) mod inspector_a11y;
pub(crate) mod inspector_ui;
pub(crate) mod rpc;
pub(crate) mod sse;
pub(crate) mod wire;

use crate::daemon::auth::{
    extract_header_token, extract_session_cookies, is_json_content_type, DaemonAuthStore,
    SESSION_TTL_SECS,
};
use crate::daemon::http::assets::{
    handle_asset_get, handle_asset_post, write_asset_method_not_allowed,
};
use crate::daemon::http::cors::{
    check_loopback_guards, same_site_cookie_mismatch_note, write_cors_preflight,
};
use crate::daemon::http::discovery::{handle_api_discovery, handle_api_schema};
use crate::daemon::http::inspector::handle_inspector_root;
use crate::daemon::http::rpc::{handle_mcp_http, handle_rpc, handle_rpc_batch};
use crate::daemon::http::sse::handle_sse;
use crate::daemon::http::wire::{
    parse_query_params, read_http_head, write_bearer_unauthorized, write_json_response,
    write_method_not_allowed, write_rpc_envelope, write_unauthorized, write_unsupported_media_type,
    HttpRequest, HttpStream, MAX_BODY_BYTES,
};
use crate::daemon::DaemonState;
use fes2_model::{ErrorCode, FesError, Principal, Request, RpcEnvelope};
use serde_json::{json, Value};
use std::io::{BufReader, Read};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::time::Duration;

const LOGOUT_COOKIE_HEADER: &str = "fes2_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/";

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

    let allowed_origins = state
        .allowed_origins
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let (req, validated_origin) = match read_guarded_http_request(
        &mut stream,
        state.http_addr,
        &allowed_origins,
        &state.auth,
    ) {
        GuardOutcome::Ready(req, origin) => (req, origin),
        GuardOutcome::Handled => return,
    };
    let origin = validated_origin.as_deref();

    if req.path == "/" {
        handle_inspector_root(&mut stream, &req, &state, origin);
        return;
    }

    if req.path == "/auth/session" {
        if req.method == "POST" {
            handle_auth_session(&mut stream, &req, &state, origin);
        } else {
            let msg = format!(
                "{} /auth/session is not allowed; use POST /auth/session with Authorization header or JSON body",
                req.method
            );
            write_method_not_allowed(&mut stream, "POST", &msg, origin);
        }
        return;
    }

    // Authenticate before route matching / 404 fallback so unauthenticated callers cannot probe route topology.
    let Some(principal) = authenticate_request(&req, &state.auth) else {
        write_unauthorized(&mut stream, origin);
        return;
    };

    dispatch_authenticated_route(&mut stream, &req, &state, principal, origin);
}

fn dispatch_authenticated_route(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: Principal,
    origin: Option<&str>,
) {
    match (req.method.as_str(), req.path.as_str()) {
        ("POST", "/auth/logout") => handle_auth_logout(stream, req, state, origin),
        (_, "/auth/logout") => write_method_not_allowed(
            stream,
            "POST",
            &format!(
                "{} /auth/logout is not allowed; use POST /auth/logout",
                req.method
            ),
            origin,
        ),
        ("GET", "/api/v2") => handle_api_discovery(stream, state, &principal, origin),
        ("GET", "/api/v2/whoami") => handle_whoami(stream, state, &principal, origin),
        ("GET", "/api/v2/health") => {
            let env = match state.execute_and_broadcast(&principal, Request::Health) {
                Ok(out) => RpcEnvelope::success(out),
                Err(err) => RpcEnvelope::failure(err),
            };
            write_rpc_envelope(stream, &env, origin);
        }
        ("GET", "/api/v2/schema.json") => handle_api_schema(stream, origin),
        ("POST", "/api/v2/rpc") => handle_rpc(stream, req, state, &principal, origin),
        ("POST", "/api/v2/rpc/batch") => handle_rpc_batch(stream, req, state, &principal, origin),
        ("GET", "/api/v2/events") => handle_sse(stream, req, state, principal, origin),
        ("GET", p) if p == "/api/v2/assets" || p.starts_with("/api/v2/assets/") => {
            handle_asset_get(stream, req, state, &principal, origin)
        }
        ("POST", p) if p == "/api/v2/assets" || p.starts_with("/api/v2/assets/") => {
            handle_asset_post(stream, req, state, &principal, origin)
        }
        (_, p) if p == "/api/v2/assets" || p.starts_with("/api/v2/assets/") => {
            write_asset_method_not_allowed(stream, &req.method, &req.path, origin)
        }
        ("POST", "/mcp") => handle_mcp_http(stream, req, state, &principal, origin),
        _ => write_json_response(
            stream,
            404,
            "Not Found",
            &json!({ "error": format!("unknown route {} {}", req.method, req.path) }),
            None,
            origin,
        ),
    }
}

enum GuardOutcome {
    Ready(HttpRequest, Option<String>),
    Handled,
}

fn is_asset_route(path: &str) -> bool {
    path == "/api/v2/assets" || path.starts_with("/api/v2/assets/")
}

fn write_wire_err(
    stream: &mut HttpStream,
    use_asset_envelope: bool,
    status: u16,
    reason: &str,
    msg: String,
    origin: Option<&str>,
) {
    let payload = if use_asset_envelope {
        let env = RpcEnvelope::failure(FesError::new(ErrorCode::InvalidArgument, msg));
        serde_json::to_value(&env).unwrap_or(Value::Null)
    } else {
        json!({ "error": msg })
    };
    write_json_response(stream, status, reason, &payload, None, origin);
}

fn read_bounded_http_body(
    mut reader: BufReader<&mut HttpStream>,
    content_len: usize,
    asset_env: bool,
    origin: Option<&str>,
) -> Option<Vec<u8>> {
    if content_len > MAX_BODY_BYTES {
        write_wire_err(
            reader.into_inner(),
            asset_env,
            413,
            "Payload Too Large",
            "HTTP body exceeds 4 MiB limit".to_owned(),
            origin,
        );
        return None;
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        if let Err(err) = reader.read_exact(&mut body) {
            write_wire_err(
                reader.into_inner(),
                asset_env,
                400,
                "Bad Request",
                format!("incomplete HTTP body: {err}"),
                origin,
            );
            return None;
        }
    }
    Some(body)
}

fn read_guarded_http_request(
    stream: &mut HttpStream,
    bound_addr: std::net::SocketAddr,
    allowed_origins: &[String],
    auth: &DaemonAuthStore,
) -> GuardOutcome {
    let mut reader = BufReader::new(stream);
    let head = match read_http_head(&mut reader) {
        Ok(h) => h,
        Err((status, reason, msg)) => {
            write_json_response(
                reader.into_inner(),
                status,
                reason,
                &json!({ "error": msg }),
                None,
                None,
            );
            return GuardOutcome::Handled;
        }
    };
    let validated_origin = match check_loopback_guards(&head.headers, bound_addr, allowed_origins) {
        Ok(origin) => origin,
        Err(msg) => {
            write_json_response(
                reader.into_inner(),
                403,
                "Forbidden",
                &json!({ "error": msg }),
                None,
                None,
            );
            return GuardOutcome::Handled;
        }
    };
    if head.method == "OPTIONS" {
        write_cors_preflight(reader.into_inner(), validated_origin.as_deref());
        return GuardOutcome::Handled;
    }

    // Only use the canonical asset FesError envelope once the caller is authenticated,
    // so unauthenticated wire errors never reveal route topology.
    let asset_env =
        is_asset_route(&head.path) && authenticate_headers(&head.headers, auth).is_some();
    let query = match parse_query_params(head.raw_query.as_deref()) {
        Ok(q) => q,
        Err(msg) => {
            write_wire_err(
                reader.into_inner(),
                asset_env,
                400,
                "Bad Request",
                msg,
                validated_origin.as_deref(),
            );
            return GuardOutcome::Handled;
        }
    };
    let Some(body) = read_bounded_http_body(
        reader,
        head.content_len,
        asset_env,
        validated_origin.as_deref(),
    ) else {
        return GuardOutcome::Handled;
    };
    GuardOutcome::Ready(
        HttpRequest {
            method: head.method,
            path: head.path,
            query,
            headers: head.headers,
            body,
        },
        validated_origin,
    )
}

fn handle_whoami(
    stream: &mut HttpStream,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    write_json_response(
        stream,
        200,
        "OK",
        &json!({
            "ok": true,
            "principal": {
                "subject": principal.actor,
                "auth_mode": principal.auth_mode,
            },
            "library": state.library_name,
        }),
        None,
        origin,
    );
}

fn handle_auth_logout(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    origin: Option<&str>,
) {
    for sid in extract_session_cookies(&req.headers) {
        let _ = state.auth.revoke_session(sid);
    }
    write_json_response(
        stream,
        200,
        "OK",
        &json!({ "ok": true, "logged_out": true }),
        Some(LOGOUT_COOKIE_HEADER),
        origin,
    );
}

fn handle_auth_session(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    origin: Option<&str>,
) {
    if req.query.contains_key("token") {
        write_json_response(
            stream,
            400,
            "Bad Request",
            &json!({ "error": "token query parameter is forbidden; use Authorization: Bearer header or JSON body" }),
            None,
            origin,
        );
        return;
    }
    let body_token = if extract_header_token(&req.headers).is_none() && !req.body.is_empty() {
        if !is_json_content_type(&req.headers) {
            write_unsupported_media_type(stream, origin);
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
        write_bearer_unauthorized(stream, origin);
        return;
    };
    let Some(principal) = state.auth.verify_bearer(tok) else {
        write_bearer_unauthorized(stream, origin);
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
                origin,
            );
            return;
        }
    };
    let cookie = format!(
        "fes2_session={session_id}; HttpOnly; SameSite=Strict; Path=/; Max-Age={SESSION_TTL_SECS}"
    );
    let cookie_warning = origin
        .zip(req.headers.get("host").map(String::as_str))
        .and_then(|(orig, host_hdr)| same_site_cookie_mismatch_note(orig, host_hdr));
    let payload = match cookie_warning {
        Some(warn) => json!({
            "ok": true,
            "expires_in_secs": SESSION_TTL_SECS,
            "cookie_warning": warn,
        }),
        None => json!({
            "ok": true,
            "expires_in_secs": SESSION_TTL_SECS,
        }),
    };
    write_json_response(stream, 200, "OK", &payload, Some(&cookie), origin);
}

fn authenticate_headers(
    headers: &std::collections::BTreeMap<String, String>,
    auth: &DaemonAuthStore,
) -> Option<Principal> {
    if headers.contains_key("authorization") || headers.contains_key("x-fes2-token") {
        let tok = extract_header_token(headers)?;
        return auth.verify_bearer(tok);
    }
    for sid in extract_session_cookies(headers) {
        if let Some(principal) = auth.verify_session(sid) {
            return Some(principal);
        }
    }
    None
}

fn authenticate_request(req: &HttpRequest, auth: &DaemonAuthStore) -> Option<Principal> {
    authenticate_headers(&req.headers, auth)
}
