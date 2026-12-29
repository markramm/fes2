//! `GET` and `POST /api/v2/assets/<kb>/<rel_path>`: serve and store non-entry files inside a KB.
//!
//! The path is checked segment by segment, and a Markdown entry cannot be written through this
//! route. File types a browser could run (HTML, SVG, XML, scripts, stylesheets) are served under
//! a sandboxing `Content-Security-Policy`, most of them as downloads.

use crate::daemon::events::DaemonEvent;
use crate::daemon::http::assets_fs::{read_contained_asset, write_contained_asset, AssetError};
use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::http::wire::{
    percent_decode_utf8, write_json_response, HttpRequest, HttpStream,
};
use crate::daemon::watch_leases::{diff_and_broadcast_leases_locked, Unlogged};
use crate::daemon::DaemonState;
use fes2_engine::sha256::sha256_bytes_hex;
use fes2_model::{
    validate_safe_name, Capability, ErrorCode, FesError, Principal, RpcEnvelope, HTTP_API_VERSION,
    HTTP_API_VERSION_HEADER,
};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

const ASSETS_PREFIX: &str = "/api/v2/assets/";
const SANDBOX_INLINE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
const SANDBOX_STRICT_CSP: &str = "default-src 'none'; sandbox";

struct AssetHeaders {
    content_type: &'static str,
    csp: Option<&'static str>,
    attachment: bool,
}

struct AuthorizedAssetTarget {
    kb: String,
    root_dir: PathBuf,
    segments: Vec<String>,
}

fn authorize_asset_target(
    path: &str,
    state: &DaemonState,
    principal: &Principal,
    cap: Capability,
) -> Result<AuthorizedAssetTarget, AssetError> {
    let (kb, raw_rel) = split_asset_target(path).map_err(AssetError::BadRequest)?;
    let Some(access) = state.read_session.resolve_asset_kb(principal, &kb, cap) else {
        return Err(AssetError::Forbidden(
            ErrorCode::PermissionDenied,
            format!("permission '{}' denied on KB '{kb}'", cap.as_str()),
        ));
    };
    if cap != Capability::Read && access.read_only {
        return Err(AssetError::Forbidden(
            ErrorCode::PermissionDenied,
            format!("knowledge base '{kb}' is read_only; write permission denied"),
        ));
    }
    let segments = parse_asset_rel_segments(raw_rel, cap != Capability::Read)
        .map_err(AssetError::BadRequest)?;
    Ok(AuthorizedAssetTarget {
        kb,
        root_dir: access.root_dir,
        segments,
    })
}

pub(crate) fn handle_asset_get(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    let target = match authorize_asset_target(&req.path, state, principal, Capability::Read) {
        Ok(t) => t,
        Err(err) => return write_asset_err(stream, err, origin),
    };
    match read_contained_asset(&target.root_dir, &target.segments) {
        Ok((bytes, leaf_name)) => {
            write_asset_response(stream, &infer_asset_headers(&leaf_name), &bytes, origin);
        }
        Err(err) => write_asset_err(stream, err, origin),
    }
}

pub(crate) fn handle_asset_post(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: &Principal,
    origin: Option<&str>,
) {
    let target = match authorize_asset_target(&req.path, state, principal, Capability::Write) {
        Ok(t) => t,
        Err(err) => return write_asset_err(stream, err, origin),
    };
    let allow_overwrite = req
        .query
        .get("overwrite")
        .is_none_or(|v| !v.eq_ignore_ascii_case("false"));
    if let Err(err) = write_contained_asset(
        &target.root_dir,
        &target.segments,
        &req.body,
        allow_overwrite,
    ) {
        return write_asset_err(stream, err, origin);
    }

    let rel_norm = target.segments.join("/");
    let sha256_ref = format!("sha256:{}", sha256_bytes_hex(&req.body));
    let payload = json!({
        "ok": true,
        "kb": target.kb,
        "path": rel_norm,
        "bytes": req.body.len(),
        "sha256": sha256_ref,
    });
    if let Ok(session) = state.session.lock() {
        diff_and_broadcast_leases_locked(state, &session, Unlogged::LeaveForWatcher);
        let seq = session
            .record_change(
                &target.kb,
                None,
                Some(&rel_norm),
                "asset.uploaded",
                &principal.actor,
            )
            .ok()
            .flatten();
        let mut ev = DaemonEvent::for_kb(
            "asset.uploaded",
            target.kb,
            json!({ "path": rel_norm, "bytes": req.body.len(), "sha256": sha256_ref }),
        )
        .with_actor(principal.actor.clone());
        if let Some(s) = seq {
            ev = ev.with_seq(s);
        }
        state.broadcast(ev);
    }
    write_json_response(stream, 201, "Created", &payload, None, origin);
}

fn split_asset_target(path: &str) -> Result<(String, &str), String> {
    let Some(rest) = path.strip_prefix(ASSETS_PREFIX) else {
        return Err("asset path must match /api/v2/assets/<kb>/<rel_path>".to_owned());
    };
    let Some((raw_kb, raw_rel)) = rest.split_once('/') else {
        return Err("asset path must include both <kb> and <rel_path>".to_owned());
    };
    let kb = percent_decode_utf8(raw_kb, "asset path")?;
    validate_safe_name("kb", &kb).map_err(|e| e.message)?;
    Ok((kb, raw_rel))
}

fn parse_asset_rel_segments(raw_rel: &str, is_write: bool) -> Result<Vec<String>, String> {
    if raw_rel.is_empty() {
        return Err("asset relative path must not be empty".to_owned());
    }
    let mut segments = Vec::new();
    for raw_seg in raw_rel.split('/') {
        if raw_seg.is_empty() {
            return Err("asset path contains empty segment or leading/trailing slash".to_owned());
        }
        let decoded = percent_decode_utf8(raw_seg, "asset path")?;
        validate_rel_segment(&decoded)?;
        segments.push(decoded);
    }
    let Some(leaf) = segments.last() else {
        return Err("asset relative path must not be empty".to_owned());
    };
    if is_write && is_markdown_entry_leaf(leaf) {
        return Err(format!(
            "writing markdown entry '{leaf}' via assets route is forbidden; use POST /api/v2/rpc create/patch"
        ));
    }
    Ok(segments)
}

fn is_markdown_entry_leaf(leaf: &str) -> bool {
    Path::new(leaf)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

fn is_windows_reserved_device_name(seg: &str) -> bool {
    let stem = seg.split('.').next().unwrap_or(seg);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn validate_rel_segment(seg: &str) -> Result<(), String> {
    if seg.is_empty()
        || seg == "."
        || seg == ".."
        || seg.contains('/')
        || seg.contains('\\')
        || seg.contains('\0')
        || seg.contains(':')
        || seg.ends_with('.')
        || seg.ends_with(' ')
        || seg.chars().any(char::is_control)
        || is_windows_reserved_device_name(seg)
    {
        return Err(format!("invalid or escaping asset path segment '{seg}'"));
    }
    if seg.eq_ignore_ascii_case(".kb")
        || seg.eq_ignore_ascii_case(".git")
        || seg.eq_ignore_ascii_case(".gitignore")
        || seg.eq_ignore_ascii_case("kb.yaml")
        || seg.eq_ignore_ascii_case(".fes2-library.toml")
        || seg.starts_with(".fes2-tmp-")
        || seg.starts_with(".fes2-asset-tmp-")
    {
        return Err(format!(
            "access to internal directory or file '{seg}' via assets route is forbidden"
        ));
    }
    Ok(())
}

fn infer_asset_headers(filename: &str) -> AssetHeaders {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let (content_type, csp, attachment) = match ext.as_deref() {
        Some("png") => ("image/png", None, false),
        Some("jpg" | "jpeg") => ("image/jpeg", None, false),
        Some("gif") => ("image/gif", None, false),
        Some("webp") => ("image/webp", None, false),
        Some("avif") => ("image/avif", None, false),
        Some("ico") => ("image/x-icon", None, false),
        Some("svg") => ("image/svg+xml", Some(SANDBOX_INLINE_CSP), false),
        Some("pdf") => ("application/pdf", None, false),
        Some("txt") => ("text/plain; charset=utf-8", None, false),
        Some("md" | "markdown") => ("text/markdown; charset=utf-8", None, false),
        Some("json") => ("application/json; charset=utf-8", None, false),
        Some("csv") => ("text/csv; charset=utf-8", None, false),
        Some("xml") => (
            "application/xml; charset=utf-8",
            Some(SANDBOX_INLINE_CSP),
            false,
        ),
        Some("html" | "htm") => ("text/html; charset=utf-8", Some(SANDBOX_STRICT_CSP), true),
        Some("xhtml") => (
            "application/xhtml+xml; charset=utf-8",
            Some(SANDBOX_STRICT_CSP),
            true,
        ),
        // Serve executable script/stylesheet types as opaque downloads so `nosniff` blocks
        // `<script src>` / `<link rel="stylesheet">` subresource execution in allowlisted UIs.
        Some("js" | "mjs" | "css") => ("application/octet-stream", Some(SANDBOX_STRICT_CSP), true),
        _ => ("application/octet-stream", None, false),
    };
    AssetHeaders {
        content_type,
        csp,
        attachment,
    }
}

fn write_asset_response(
    stream: &mut HttpStream,
    hdrs: &AssetHeaders,
    body: &[u8],
    origin: Option<&str>,
) {
    let mut head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n{}: {}\r\n",
        hdrs.content_type,
        body.len(),
        fes2_model::HTTP_API_VERSION_HEADER,
        fes2_model::HTTP_API_VERSION,
    );
    if let Some(csp) = hdrs.csp {
        head.push_str(&format!("Content-Security-Policy: {csp}\r\n"));
    }
    if hdrs.attachment {
        head.push_str("Content-Disposition: attachment\r\n");
    }
    append_cors_headers(&mut head, origin);
    head.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

pub(crate) fn write_asset_method_not_allowed(
    stream: &mut HttpStream,
    method: &str,
    path: &str,
    origin: Option<&str>,
) {
    let msg =
        format!("{method} {path} is not allowed; use GET or POST /api/v2/assets/<kb>/<rel_path>");
    let env = RpcEnvelope::failure(FesError::new(ErrorCode::InvalidArgument, msg));
    let body = serde_json::to_vec(&env).unwrap_or_else(|_| b"{}".to_vec());
    let mut hdr = format!(
        "HTTP/1.1 405 Method Not Allowed\r\nAllow: GET, POST\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{HTTP_API_VERSION_HEADER}: {HTTP_API_VERSION}\r\n",
        body.len()
    );
    append_cors_headers(&mut hdr, origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn write_asset_err(stream: &mut HttpStream, err: AssetError, origin: Option<&str>) {
    let (status, reason, code, msg) = match err {
        AssetError::BadRequest(m) => (400, "Bad Request", ErrorCode::InvalidArgument, m),
        AssetError::Forbidden(c, m) => (403, "Forbidden", c, m),
        AssetError::NotFound(m) => (404, "Not Found", ErrorCode::NotFound, m),
        AssetError::Conflict(m) => (409, "Conflict", ErrorCode::Conflict, m),
        AssetError::PayloadTooLarge(m) => (413, "Payload Too Large", ErrorCode::InvalidArgument, m),
        AssetError::Internal(m) => (500, "Internal Server Error", ErrorCode::IoError, m),
    };
    let env = RpcEnvelope::failure(FesError::new(code, msg));
    let val = serde_json::to_value(&env).unwrap_or(Value::Null);
    write_json_response(stream, status, reason, &val, None, origin);
}
