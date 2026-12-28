//! Decides which browser origins may call the daemon, and answers `OPTIONS` preflight requests.
//!
//! Only loopback origins and a fixed set of desktop webview origins are accepted. A request whose
//! `Host` header is not loopback is refused, which blocks DNS rebinding.

use crate::daemon::auth::{is_allowed_origin, is_loopback_authority};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::SocketAddr;

/// Validates an `--allow-origin` value, permitting only exact `http`/`https` loopback origins
/// (`127.0.0.1`, `localhost`, `[::1]`, `<label>.localhost`, with optional non-zero port) or
/// explicit local desktop webview origins (`tauri://localhost`, `app://localhost`,
/// `capacitor://localhost`), rejecting wildcards, paths, userinfo, and non-loopback hosts.
pub fn validate_loopback_origin(raw: &str) -> Result<String, FesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('*')
        || trimmed.contains('@')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(invalid_origin_err(
            raw,
            "wildcards, userinfo, and whitespace are forbidden",
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    for webview_scheme in ["tauri", "app", "capacitor"] {
        let prefix = format!("{webview_scheme}://");
        if let Some(rest) = lower.strip_prefix(&prefix) {
            if rest == "localhost" {
                return Ok(format!("{webview_scheme}://localhost"));
            }
            return Err(invalid_origin_err(
                raw,
                "local webview scheme origins must be exact '<scheme>://localhost' with no path or port",
            ));
        }
    }
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = lower.strip_prefix("https://") {
        ("https", r)
    } else {
        return Err(invalid_origin_err(
            raw,
            "origin must start with 'http://', 'https://', or a local webview scheme ('tauri://localhost', 'app://localhost', 'capacitor://localhost')",
        ));
    };

    if rest.is_empty() || rest.contains('/') || rest.contains('?') || rest.contains('#') {
        return Err(invalid_origin_err(
            raw,
            "origin must contain only scheme, loopback host, and optional port (no path/query/fragment)",
        ));
    }

    if !is_strict_loopback_origin_authority(rest) {
        return Err(invalid_origin_err(
            raw,
            "only loopback hosts ('127.0.0.1', 'localhost', '<app>.localhost', '[::1]') with valid optional port are permitted",
        ));
    }

    Ok(format!("{scheme}://{rest}"))
}

/// Validates a slice of `--allow-origin` values, returning normalized deduplicated origins.
pub fn validate_allowed_origins(origins: &[String]) -> Result<Vec<String>, FesError> {
    let mut out = Vec::with_capacity(origins.len());
    for raw in origins {
        let normalized = validate_loopback_origin(raw)?;
        if !out.contains(&normalized) {
            out.push(normalized);
        }
    }
    Ok(out)
}

fn is_strict_loopback_origin_authority(authority: &str) -> bool {
    if matches!(authority, "localhost" | "127.0.0.1" | "[::1]") {
        return true;
    }
    for prefix in ["localhost:", "127.0.0.1:", "[::1]:"] {
        if let Some(port_raw) = authority.strip_prefix(prefix) {
            return is_nonzero_port(port_raw);
        }
    }
    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if let Some(label) = host.strip_suffix(".localhost") {
        let valid_label = !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if valid_label {
            return port_opt.is_none_or(is_nonzero_port);
        }
    }
    false
}

fn is_nonzero_port(port_raw: &str) -> bool {
    !port_raw.is_empty()
        && port_raw.bytes().all(|b| b.is_ascii_digit())
        && port_raw.parse::<u16>().is_ok_and(|p| p > 0)
}

pub(crate) fn extract_authority_host(authority: &str) -> &str {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &trimmed[..=end + 1];
        }
    }
    trimmed.split(':').next().unwrap_or(trimmed)
}

pub(crate) fn extract_origin_host(origin: &str) -> Option<&str> {
    let (_, rest) = origin.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.is_empty() {
        return None;
    }
    Some(extract_authority_host(authority))
}

/// Returns an actionable browser cookie warning when a validated `Origin` uses a custom desktop
/// webview scheme (`tauri://`, `app://`, `capacitor://`) or a different loopback hostname than
/// the daemon's `Host` header (e.g. `localhost` vs `127.0.0.1`), where browsers withhold
/// `SameSite=Strict` cookies.
pub(crate) fn same_site_cookie_mismatch_note(origin: &str, host_header: &str) -> Option<String> {
    let trimmed = origin.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Some(format!(
            "Webview Origin '{trimmed}' uses a non-HTTP scheme and is always cross-site against HTTP loopback; browsers withhold SameSite=Strict session cookies, so authenticate requests directly with Authorization: Bearer <token> or X-Fes2-Token: <token>."
        ));
    }
    let origin_host = extract_origin_host(trimmed)?;
    let daemon_host = extract_authority_host(host_header);
    if origin_host.eq_ignore_ascii_case(daemon_host) {
        return None;
    }
    Some(format!(
        "Origin host '{origin_host}' differs from daemon Host '{daemon_host}'; browsers withhold SameSite=Strict session cookies across localhost <-> 127.0.0.1. Align both URLs on the same loopback host (e.g. --bind {origin_host}:<port>) or pass Authorization: Bearer / X-Fes2-Token headers."
    ))
}

fn invalid_origin_err(raw: &str, detail: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("invalid --allow-origin '{raw}': {detail}"),
    )
    .with_suggestion(
        "Use a loopback origin like 'http://localhost:5173' or 'http://127.0.0.1:3000'.",
    )
}

/// Enforces loopback `Host` (DNS-rebinding defense) and exact/allowlisted `Origin` checks.
///
/// Returns `Ok(Some(validated_origin))` when a valid `Origin` header was present, or
/// `Ok(None)` when no `Origin` header was sent (e.g. non-browser CLI/curl client).
pub(crate) fn check_loopback_guards(
    headers: &BTreeMap<String, String>,
    bound_addr: SocketAddr,
    allowed_origins: &[String],
) -> Result<Option<String>, String> {
    let Some(host) = headers.get("host") else {
        return Err("missing Host header (DNS-rebinding protection)".to_owned());
    };
    if !is_loopback_authority(host) {
        return Err(format!("non-loopback Host '{host}' rejected"));
    }
    if let Some(origin) = headers.get("origin") {
        let trimmed = origin.trim();
        if !is_allowed_origin(trimmed, bound_addr, allowed_origins) {
            if validate_loopback_origin(trimmed).is_ok() {
                return Err(format!(
                    "unpermitted Origin '{origin}' rejected (expected 'http://{bound_addr}'; open http://{bound_addr}/ directly or pass --allow-origin {trimmed} — note SameSite=Strict cookies require matching localhost vs 127.0.0.1 hostnames)"
                ));
            }
            return Err(format!(
                "unpermitted Origin '{origin}' rejected (expected 'http://{bound_addr}')"
            ));
        }
        return Ok(Some(trimmed.to_owned()));
    }
    Ok(None)
}

/// Appends verified loopback CORS headers onto a response header block.
pub(crate) fn append_cors_headers(hdr: &mut String, validated_origin: Option<&str>) {
    if let Some(origin) = validated_origin {
        hdr.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\n\
             Access-Control-Allow-Credentials: true\r\n\
             Access-Control-Expose-Headers: X-Fes2-Api-Version, Retry-After\r\n\
             Vary: Origin\r\n"
        ));
    } else {
        hdr.push_str("Vary: Origin\r\n");
    }
}

/// Writes a `204 No Content` CORS preflight response for `OPTIONS` requests.
pub(crate) fn write_cors_preflight<W: Write>(stream: &mut W, validated_origin: Option<&str>) {
    let mut hdr = String::from("HTTP/1.1 204 No Content\r\n");
    if let Some(origin) = validated_origin {
        hdr.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Credentials: true\r\n"
        ));
    }
    hdr.push_str(
        "Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID, X-Fes2-Token\r\n\
         Access-Control-Max-Age: 600\r\n\
         Vary: Origin\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n",
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::{validate_allowed_origins, validate_loopback_origin};
    use fes2_model::ErrorCode;

    #[test]
    fn validates_and_normalizes_loopback_origins() {
        assert_eq!(
            validate_loopback_origin("http://localhost:5173").unwrap(),
            "http://localhost:5173"
        );
        assert_eq!(
            validate_loopback_origin("HTTPS://127.0.0.1:8443").unwrap(),
            "https://127.0.0.1:8443"
        );
        assert_eq!(
            validate_loopback_origin("http://[::1]:3000").unwrap(),
            "http://[::1]:3000"
        );
        assert_eq!(
            validate_loopback_origin("http://localhost").unwrap(),
            "http://localhost"
        );
        assert_eq!(
            validate_loopback_origin("tauri://localhost").unwrap(),
            "tauri://localhost"
        );
        assert_eq!(
            validate_loopback_origin("http://tauri.localhost:1420").unwrap(),
            "http://tauri.localhost:1420"
        );
        assert_eq!(
            validate_loopback_origin("app://localhost").unwrap(),
            "app://localhost"
        );
        assert_eq!(
            validate_loopback_origin("capacitor://localhost").unwrap(),
            "capacitor://localhost"
        );
        assert_eq!(
            validate_allowed_origins(&[
                "http://localhost:5173".into(),
                "HTTP://LOCALHOST:5173".into(),
            ])
            .unwrap(),
            vec!["http://localhost:5173".to_owned()]
        );
    }

    #[test]
    fn rejects_wildcards_non_loopback_and_malformed_origins() {
        for bad in [
            "*",
            "http://*",
            "http://localhost:*",
            "https://example.com",
            "http://192.168.1.10:5173",
            "http://0.0.0.0:5173",
            "http://localhost.evil.com:5173",
            "http://localhost:5173/path",
            "http://localhost:5173/",
            "http://user@localhost:5173",
            "http://localhost:0",
            "http://localhost:99999",
            "ws://localhost:5173",
            "tauri://evil.com",
            "tauri://localhost:5173",
            "tauri://localhost/path",
            "http://sub.tauri.localhost:5173",
            "http://-bad.localhost:5173",
            "null",
            "",
        ] {
            let err = validate_loopback_origin(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument, "origin={bad:?}");
        }
    }
}
