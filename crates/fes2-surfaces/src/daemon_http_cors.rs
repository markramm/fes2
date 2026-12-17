//! Verified loopback CORS validation, DNS-rebinding guards, and `OPTIONS` preflight handling.

use crate::daemon_auth::{is_allowed_origin, is_loopback_authority};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::SocketAddr;

/// Validates an `--allow-origin` value, permitting only exact `http`/`https` loopback origins
/// (`127.0.0.1`, `localhost`, `[::1]`, with optional non-zero port) and rejecting wildcards,
/// paths, userinfo, and non-loopback hosts.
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
    let (scheme, rest) = if let Some(r) = lower.strip_prefix("http://") {
        ("http", r)
    } else if let Some(r) = lower.strip_prefix("https://") {
        ("https", r)
    } else {
        return Err(invalid_origin_err(
            raw,
            "origin must start with 'http://' or 'https://'",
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
            "only loopback hosts ('127.0.0.1', 'localhost', '[::1]') with valid optional port are permitted",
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
            return !port_raw.is_empty()
                && port_raw.bytes().all(|b| b.is_ascii_digit())
                && port_raw.parse::<u16>().is_ok_and(|p| p > 0);
        }
    }
    false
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
            "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Credentials: true\r\nVary: Origin\r\n"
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
         Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID\r\n\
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
            "null",
            "",
        ] {
            let err = validate_loopback_origin(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidArgument, "origin={bad:?}");
        }
    }
}
