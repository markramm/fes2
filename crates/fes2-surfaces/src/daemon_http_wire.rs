//! Low-level HTTP/1.1 stream wrapper, header parser, and CORS-aware response writers.

use crate::daemon_auth::parse_http_headers;
use crate::daemon_http_cors::append_cors_headers;
use fes2_model::{RpcEnvelope, HTTP_API_VERSION, HTTP_API_VERSION_HEADER};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 16 * 1024;
pub(crate) const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

pub(crate) struct HttpRequest {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: BTreeMap<String, String>,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) body: Vec<u8>,
}

pub(crate) struct HttpHead {
    pub(crate) method: String,
    pub(crate) path: String,
    pub(crate) query: BTreeMap<String, String>,
    pub(crate) headers: BTreeMap<String, String>,
    pub(crate) content_len: usize,
}

pub(crate) enum HttpStream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
}

impl HttpStream {
    pub(crate) fn set_read_timeout(&self, dur: Option<Duration>) {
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

    pub(crate) fn set_write_timeout(&self, dur: Option<Duration>) {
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

pub(crate) fn read_http_head<R: BufRead>(
    reader: &mut R,
) -> Result<HttpHead, (u16, &'static str, String)> {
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

    reject_duplicate_auth_headers(&lines[1..])?;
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
    Ok(HttpHead {
        method,
        path,
        query,
        headers,
        content_len,
    })
}

fn reject_duplicate_auth_headers(lines: &[String]) -> Result<(), (u16, &'static str, String)> {
    let mut seen_auth = false;
    let mut seen_token = false;
    for hline in lines {
        let Some((raw_k, _)) = hline.split_once(':') else {
            continue;
        };
        match raw_k.trim().to_ascii_lowercase().as_str() {
            "authorization" => {
                if seen_auth {
                    return Err((
                        400,
                        "Bad Request",
                        "duplicate 'authorization' header rejected".to_owned(),
                    ));
                }
                seen_auth = true;
            }
            "x-fes2-token" => {
                if seen_token {
                    return Err((
                        400,
                        "Bad Request",
                        "duplicate 'x-fes2-token' header rejected".to_owned(),
                    ));
                }
                seen_token = true;
            }
            _ => {}
        }
    }
    Ok(())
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

pub(crate) fn write_bearer_unauthorized(stream: &mut HttpStream, origin: Option<&str>) {
    write_json_response(
        stream,
        401,
        "Unauthorized",
        &json!({ "error": "missing or invalid bearer token" }),
        None,
        origin,
    );
}

pub(crate) fn write_unauthorized(stream: &mut HttpStream, origin: Option<&str>) {
    write_json_response(
        stream,
        401,
        "Unauthorized",
        &json!({ "error": "missing or invalid bearer token / session cookie" }),
        None,
        origin,
    );
}

pub(crate) fn write_unsupported_media_type(stream: &mut HttpStream, origin: Option<&str>) {
    write_json_response(
        stream,
        415,
        "Unsupported Media Type",
        &json!({ "error": "Content-Type must be application/json" }),
        None,
        origin,
    );
}

pub(crate) fn write_method_not_allowed(
    stream: &mut HttpStream,
    allow: &str,
    msg: &str,
    origin: Option<&str>,
) {
    let body = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_else(|_| b"{}".to_vec());
    let mut hdr = format!(
        "HTTP/1.1 405 Method Not Allowed\r\nAllow: {allow}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{HTTP_API_VERSION_HEADER}: {HTTP_API_VERSION}\r\n",
        body.len()
    );
    append_cors_headers(&mut hdr, origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

pub(crate) fn write_rpc_envelope(stream: &mut HttpStream, env: &RpcEnvelope, origin: Option<&str>) {
    let val = serde_json::to_value(env).unwrap_or(Value::Null);
    write_json_response(stream, 200, "OK", &val, None, origin);
}

pub(crate) fn write_json_response(
    stream: &mut HttpStream,
    status: u16,
    reason: &str,
    body_val: &Value,
    set_cookie: Option<&str>,
    validated_origin: Option<&str>,
) {
    let body = serde_json::to_vec(body_val).unwrap_or_else(|_| b"{}".to_vec());
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{HTTP_API_VERSION_HEADER}: {HTTP_API_VERSION}\r\n",
        body.len()
    );
    if let Some(cookie) = set_cookie {
        hdr.push_str(&format!("Set-Cookie: {cookie}\r\n"));
    }
    append_cors_headers(&mut hdr, validated_origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

pub(crate) fn write_raw_response(
    stream: &mut HttpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
    validated_origin: Option<&str>,
) {
    let mut hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{HTTP_API_VERSION_HEADER}: {HTTP_API_VERSION}\r\n",
        body.len()
    );
    append_cors_headers(&mut hdr, validated_origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
