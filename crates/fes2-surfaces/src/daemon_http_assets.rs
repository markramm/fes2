//! Path-contained HTTP static asset endpoints (`GET` / `POST /api/v2/assets/<kb>/<rel_path>`).

use crate::daemon::DaemonState;
use crate::daemon_auth::generate_random_hex_token;
use crate::daemon_events::DaemonEvent;
use crate::daemon_http_cors::append_cors_headers;
use crate::daemon_http_wire::{write_json_response, HttpRequest, HttpStream};
use fes2_engine::sha256::sha256_bytes_hex;
use fes2_model::{validate_safe_name, Capability, Principal};
use serde_json::json;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

const ASSETS_PREFIX: &str = "/api/v2/assets/";
const MAX_ASSET_READ_BYTES: u64 = 32 * 1024 * 1024;

struct AssetHeaders {
    content_type: &'static str,
    sandbox_csp: bool,
    attachment: bool,
}

enum AssetError {
    BadRequest(String),
    Forbidden(&'static str, String),
    NotFound(String),
    Conflict(String),
    PayloadTooLarge(String),
    Internal(String),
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
            "PERMISSION_DENIED",
            format!("permission '{}' denied on KB '{kb}'", cap.as_str()),
        ));
    };
    if cap != Capability::Read && access.read_only {
        return Err(AssetError::Forbidden(
            "READ_ONLY",
            format!(
                "knowledge base '{kb}' is read_only; write permission denied (PERMISSION_DENIED)"
            ),
        ));
    }
    let segments = parse_asset_rel_segments(raw_rel).map_err(AssetError::BadRequest)?;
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
    state.broadcast(
        DaemonEvent::for_kb(
            "asset.uploaded",
            target.kb,
            json!({ "path": rel_norm, "bytes": req.body.len(), "sha256": sha256_ref }),
        )
        .with_actor(principal.actor.clone()),
    );
    write_json_response(stream, 201, "Created", &payload, None, origin);
}

fn split_asset_target(path: &str) -> Result<(String, &str), String> {
    let Some(rest) = path.strip_prefix(ASSETS_PREFIX) else {
        return Err("asset path must match /api/v2/assets/<kb>/<rel_path>".to_owned());
    };
    let Some((raw_kb, raw_rel)) = rest.split_once('/') else {
        return Err("asset path must include both <kb> and <rel_path>".to_owned());
    };
    let kb = percent_decode_utf8(raw_kb)?;
    validate_safe_name("kb", &kb).map_err(|e| e.message)?;
    Ok((kb, raw_rel))
}

fn parse_asset_rel_segments(raw_rel: &str) -> Result<Vec<String>, String> {
    if raw_rel.is_empty() {
        return Err("asset relative path must not be empty".to_owned());
    }
    let mut segments = Vec::new();
    for raw_seg in raw_rel.split('/') {
        if raw_seg.is_empty() {
            return Err("asset path contains empty segment or leading/trailing slash".to_owned());
        }
        let decoded = percent_decode_utf8(raw_seg)?;
        validate_rel_segment(&decoded)?;
        segments.push(decoded);
    }
    if segments.is_empty() {
        return Err("asset relative path must not be empty".to_owned());
    }
    if segments.len() == 1
        && (segments[0].eq_ignore_ascii_case("kb.yaml")
            || segments[0].eq_ignore_ascii_case(".fes2-library.toml"))
    {
        return Err(format!(
            "access to KB configuration file '{}' via assets route is forbidden",
            segments[0]
        ));
    }
    Ok(segments)
}

fn validate_rel_segment(seg: &str) -> Result<(), String> {
    let has_drive =
        seg.len() >= 2 && seg.as_bytes()[0].is_ascii_alphabetic() && seg.as_bytes()[1] == b':';
    if seg.is_empty()
        || seg == "."
        || seg == ".."
        || seg.contains('/')
        || seg.contains('\\')
        || seg.contains('\0')
        || has_drive
        || seg.chars().any(char::is_control)
    {
        return Err(format!("invalid or escaping asset path segment '{seg}'"));
    }
    if seg.eq_ignore_ascii_case(".kb")
        || seg.eq_ignore_ascii_case(".git")
        || seg.starts_with(".fes2-tmp-")
    {
        return Err(format!(
            "access to internal directory or file '{seg}' via assets route is forbidden"
        ));
    }
    Ok(())
}

fn percent_decode_utf8(raw: &str) -> Result<String, String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' {
            let (Some(&hi), Some(&lo)) = (bytes.get(idx + 1), bytes.get(idx + 2)) else {
                return Err("truncated percent-encoding in asset path".to_owned());
            };
            let (Some(h), Some(l)) = (hex_nibble(hi), hex_nibble(lo)) else {
                return Err("invalid hex digit in percent-encoded asset path".to_owned());
            };
            out.push((h << 4) | l);
            idx += 3;
        } else {
            out.push(bytes[idx]);
            idx += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "asset path is not valid UTF-8".to_owned())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn read_contained_asset(
    kb_root: &Path,
    segments: &[String],
) -> Result<(Vec<u8>, String), AssetError> {
    let canon_root = std::fs::canonicalize(kb_root)
        .map_err(|e| AssetError::Internal(format!("failed resolving KB root: {e}")))?;
    let mut cur = canon_root.clone();
    for (idx, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let meta = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(AssetError::NotFound("asset not found".to_owned()));
            }
            Err(e) => return Err(AssetError::Internal(format!("asset stat failed: {e}"))),
        };
        if meta.file_type().is_symlink() {
            return Err(AssetError::BadRequest(
                "symlinked asset path rejected".to_owned(),
            ));
        }
        let is_last = idx + 1 == segments.len();
        if !is_last && !meta.is_dir() {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
        if is_last && !meta.is_file() {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
    }
    let canon_target = std::fs::canonicalize(&cur)
        .map_err(|_| AssetError::BadRequest("asset path escapes KB root".to_owned()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(AssetError::BadRequest(
            "asset path resolves outside KB root".to_owned(),
        ));
    }

    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let file = match opts.open(&canon_target) {
        Ok(f) => f,
        Err(e) if is_symlink_loop_io_error(&e) => {
            return Err(AssetError::BadRequest(
                "symlinked asset path rejected".to_owned(),
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
        Err(e) => return Err(AssetError::Internal(format!("failed opening asset: {e}"))),
    };
    let meta = file
        .metadata()
        .map_err(|e| AssetError::Internal(format!("failed reading asset metadata: {e}")))?;
    if !meta.is_file() {
        return Err(AssetError::NotFound("asset not found".to_owned()));
    }
    if meta.len() > MAX_ASSET_READ_BYTES {
        return Err(AssetError::PayloadTooLarge(
            "asset exceeds maximum readable size (32 MiB)".to_owned(),
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_ASSET_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AssetError::Internal(format!("failed reading asset bytes: {e}")))?;
    if bytes.len() as u64 > MAX_ASSET_READ_BYTES {
        return Err(AssetError::PayloadTooLarge(
            "asset exceeds maximum readable size (32 MiB)".to_owned(),
        ));
    }
    let leaf = segments.last().cloned().unwrap_or_default();
    Ok((bytes, leaf))
}

fn write_contained_asset(
    kb_root: &Path,
    segments: &[String],
    body: &[u8],
    allow_overwrite: bool,
) -> Result<(), AssetError> {
    let canon_root = std::fs::canonicalize(kb_root)
        .map_err(|e| AssetError::Internal(format!("failed resolving KB root: {e}")))?;
    let Some((leaf, parent_segs)) = segments.split_last() else {
        return Err(AssetError::BadRequest(
            "asset relative path must not be empty".to_owned(),
        ));
    };
    let parent_dir = ensure_contained_parent_dirs(&canon_root, parent_segs)?;
    let target_path = parent_dir.join(leaf);
    check_existing_asset_target(&target_path, allow_overwrite)?;

    let rand_hex = generate_random_hex_token()
        .map_err(|e| AssetError::Internal(format!("failed generating temp name: {}", e.message)))?;
    let tmp_path = parent_dir.join(format!(".fes2-tmp-asset-{}", &rand_hex[..16]));
    write_temp_asset_file(&tmp_path, body)?;

    if !allow_overwrite {
        let link_res = std::fs::hard_link(&tmp_path, &target_path);
        let _ = std::fs::remove_file(&tmp_path);
        return match link_res {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(AssetError::Conflict(
                "asset already exists and overwrite=false".to_owned(),
            )),
            Err(e) => Err(AssetError::Internal(format!(
                "failed finalizing asset: {e}"
            ))),
        };
    }

    if let Err(err) = check_existing_asset_target(&target_path, true) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    std::fs::rename(&tmp_path, &target_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        AssetError::Internal(format!("failed committing uploaded asset: {e}"))
    })
}

fn ensure_contained_parent_dirs(
    canon_root: &Path,
    parent_segs: &[String],
) -> Result<PathBuf, AssetError> {
    let mut cur = canon_root.to_path_buf();
    for seg in parent_segs {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(AssetError::BadRequest(
                        "symlinked parent directory rejected".to_owned(),
                    ));
                }
                if !meta.is_dir() {
                    return Err(AssetError::BadRequest(
                        "parent path component is not a directory".to_owned(),
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if let Err(ce) = std::fs::create_dir(&cur) {
                    if ce.kind() != ErrorKind::AlreadyExists {
                        return Err(AssetError::Internal(format!(
                            "failed creating asset directory: {ce}"
                        )));
                    }
                }
                let meta = std::fs::symlink_metadata(&cur).map_err(|se| {
                    AssetError::Internal(format!("failed verifying asset directory: {se}"))
                })?;
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(AssetError::BadRequest(
                        "symlinked or invalid asset parent directory rejected".to_owned(),
                    ));
                }
            }
            Err(e) => {
                return Err(AssetError::Internal(format!(
                    "failed inspecting asset parent directory: {e}"
                )));
            }
        }
        let canon_cur = std::fs::canonicalize(&cur)
            .map_err(|_| AssetError::BadRequest("asset parent escapes KB root".to_owned()))?;
        if !canon_cur.starts_with(canon_root) {
            return Err(AssetError::BadRequest(
                "asset parent resolves outside KB root".to_owned(),
            ));
        }
    }
    Ok(cur)
}

fn check_existing_asset_target(
    target_path: &Path,
    allow_overwrite: bool,
) -> Result<(), AssetError> {
    match std::fs::symlink_metadata(target_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(AssetError::BadRequest(
                    "refusing to write through symlinked asset path".to_owned(),
                ));
            }
            if !meta.is_file() {
                return Err(AssetError::BadRequest(
                    "target asset path exists and is not a regular file".to_owned(),
                ));
            }
            if !allow_overwrite {
                return Err(AssetError::Conflict(
                    "asset already exists and overwrite=false".to_owned(),
                ));
            }
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AssetError::Internal(format!(
            "failed inspecting asset target path: {e}"
        ))),
    }
}

fn write_temp_asset_file(tmp_path: &Path, body: &[u8]) -> Result<(), AssetError> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    apply_nofollow(&mut opts);
    let mut file = opts
        .open(tmp_path)
        .map_err(|e| AssetError::Internal(format!("failed creating temp asset file: {e}")))?;
    if let Err(e) = file.write_all(body).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(tmp_path);
        return Err(AssetError::Internal(format!(
            "failed writing temp asset file: {e}"
        )));
    }
    Ok(())
}

fn infer_asset_headers(filename: &str) -> AssetHeaders {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let (content_type, sandbox_csp, attachment) = match ext.as_deref() {
        Some("png") => ("image/png", false, false),
        Some("jpg" | "jpeg") => ("image/jpeg", false, false),
        Some("gif") => ("image/gif", false, false),
        Some("webp") => ("image/webp", false, false),
        Some("avif") => ("image/avif", false, false),
        Some("ico") => ("image/x-icon", false, false),
        Some("svg") => ("image/svg+xml", true, false),
        Some("pdf") => ("application/pdf", false, false),
        Some("txt") => ("text/plain; charset=utf-8", false, false),
        Some("md" | "markdown") => ("text/markdown; charset=utf-8", false, false),
        Some("json") => ("application/json; charset=utf-8", false, false),
        Some("csv") => ("text/csv; charset=utf-8", false, false),
        Some("css") => ("text/css; charset=utf-8", false, false),
        Some("xml") => ("application/xml; charset=utf-8", true, false),
        Some("html" | "htm") => ("text/html; charset=utf-8", true, true),
        Some("xhtml") => ("application/xhtml+xml; charset=utf-8", true, true),
        Some("js" | "mjs") => ("text/javascript; charset=utf-8", true, true),
        _ => ("application/octet-stream", false, false),
    };
    AssetHeaders {
        content_type,
        sandbox_csp,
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
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\n",
        hdrs.content_type,
        body.len()
    );
    if hdrs.sandbox_csp {
        head.push_str("Content-Security-Policy: sandbox\r\n");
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

fn write_asset_err(stream: &mut HttpStream, err: AssetError, origin: Option<&str>) {
    let (status, reason, code, msg) = match err {
        AssetError::BadRequest(m) => (400, "Bad Request", "INVALID_ARGUMENT", m),
        AssetError::Forbidden(c, m) => (403, "Forbidden", c, m),
        AssetError::NotFound(m) => (404, "Not Found", "NOT_FOUND", m),
        AssetError::Conflict(m) => (409, "Conflict", "CONFLICT", m),
        AssetError::PayloadTooLarge(m) => (413, "Payload Too Large", "INVALID_ARGUMENT", m),
        AssetError::Internal(m) => (500, "Internal Server Error", "IO_ERROR", m),
    };
    write_json_response(
        stream,
        status,
        reason,
        &json!({ "ok": false, "code": code, "error": msg }),
        None,
        origin,
    );
}

#[cfg(unix)]
fn unix_o_nofollow_flag() -> Option<i32> {
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )) {
        return Some(0x0100);
    }
    if cfg!(all(
        target_os = "linux",
        any(target_arch = "aarch64", target_arch = "arm")
    )) {
        return Some(0x8000);
    }
    if cfg!(all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    )) {
        return Some(0x20000);
    }
    None
}

#[cfg(unix)]
fn apply_nofollow(opts: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(flag) = unix_o_nofollow_flag() {
        opts.custom_flags(flag);
    }
}

#[cfg(not(unix))]
fn apply_nofollow(_opts: &mut OpenOptions) {}

#[cfg(unix)]
fn is_symlink_loop_io_error(err: &std::io::Error) -> bool {
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )) {
        return err.raw_os_error() == Some(62);
    }
    if cfg!(target_os = "freebsd") {
        return matches!(err.raw_os_error(), Some(62 | 31));
    }
    if cfg!(target_os = "linux") {
        return err.raw_os_error() == Some(40);
    }
    false
}

#[cfg(not(unix))]
fn is_symlink_loop_io_error(_err: &std::io::Error) -> bool {
    false
}
