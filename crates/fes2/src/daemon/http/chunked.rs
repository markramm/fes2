//! How a request states the length of its body, and the reader for `Transfer-Encoding: chunked`.

use crate::daemon::http::wire::{MAX_BODY_BYTES, MAX_HEADER_BYTES};
use std::collections::BTreeMap;
use std::io::{BufRead, Read};

type WireError = (u16, &'static str, String);

/// Longest chunk-size line that counts as plain framing: eight hex digits and CRLF.
const PLAIN_SIZE_LINE_BYTES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyFraming {
    Length(usize),
    Chunked,
}

/// Reads the framing headers. Both headers at once is refused, not resolved: two parties that pick
/// differently would disagree on where the request ends (RFC 9112 §6.1).
pub(crate) fn body_framing(headers: &BTreeMap<String, String>) -> Result<BodyFraming, WireError> {
    let length = headers.get("content-length");
    if let Some(coding) = headers.get("transfer-encoding") {
        if length.is_some() {
            return Err(bad_request(
                "Transfer-Encoding and Content-Length cannot be combined",
            ));
        }
        if !coding.eq_ignore_ascii_case("chunked") {
            return Err((
                501,
                "Not Implemented",
                format!("unsupported Transfer-Encoding '{coding}'; only 'chunked' is supported"),
            ));
        }
        return Ok(BodyFraming::Chunked);
    }
    let Some(raw) = length else {
        return Ok(BodyFraming::Length(0));
    };
    raw.parse::<usize>()
        .map(BodyFraming::Length)
        .map_err(|_| bad_request(&format!("invalid Content-Length '{raw}'")))
}

pub(crate) fn read_body<R: BufRead>(
    reader: &mut R,
    framing: BodyFraming,
) -> Result<Vec<u8>, WireError> {
    match framing {
        BodyFraming::Length(len) => {
            let mut body = Vec::new();
            read_data(reader, &mut body, len)?;
            Ok(body)
        }
        BodyFraming::Chunked => read_chunks(reader),
    }
}

/// Decodes a chunked body. Extensions and trailers are dropped; together they may take 16 KiB.
fn read_chunks<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, WireError> {
    let mut body = Vec::new();
    let mut spare = MAX_HEADER_BYTES;
    loop {
        let line = read_line(reader, spare + PLAIN_SIZE_LINE_BYTES)?;
        spare -= line.len().saturating_sub(PLAIN_SIZE_LINE_BYTES).min(spare);
        let size = parse_chunk_size(&line)?;
        if size == 0 {
            break;
        }
        read_data(reader, &mut body, size)?;
        if read_line(reader, 2)? != b"\r\n" {
            return Err(bad_request("HTTP chunk is longer than its stated size"));
        }
    }
    loop {
        let line = read_line(reader, spare)?;
        spare -= line.len().min(spare);
        if line == b"\r\n" {
            return Ok(body);
        }
    }
}

fn parse_chunk_size(line: &[u8]) -> Result<usize, WireError> {
    let text = String::from_utf8_lossy(line);
    let digits = text.split(';').next().unwrap_or("").trim();
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad_request("invalid HTTP chunk size"));
    }
    // Only a number too large for `usize` is left to fail here.
    usize::from_str_radix(digits, 16).map_err(|_| too_large())
}

/// Appends `len` bytes to `body`, which may not grow past the body limit.
fn read_data<R: BufRead>(reader: &mut R, body: &mut Vec<u8>, len: usize) -> Result<(), WireError> {
    if len > MAX_BODY_BYTES - body.len() {
        return Err(too_large());
    }
    let start = body.len();
    body.resize(start + len, 0);
    reader
        .read_exact(&mut body[start..])
        .map_err(|e| bad_request(&format!("incomplete HTTP body: {e}")))
}

/// Reads one line of chunk framing, which must end in CRLF within `limit` bytes.
fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<Vec<u8>, WireError> {
    let mut line = Vec::new();
    reader
        .by_ref()
        .take(limit as u64)
        .read_until(b'\n', &mut line)
        .map_err(|e| bad_request(&format!("incomplete HTTP body: {e}")))?;
    if line.ends_with(b"\r\n") {
        Ok(line)
    } else if line.len() < limit && !line.ends_with(b"\n") {
        Err(bad_request("incomplete HTTP body: unexpected EOF"))
    } else {
        Err(bad_request("malformed or oversized HTTP chunk framing"))
    }
}

fn bad_request(msg: &str) -> WireError {
    (400, "Bad Request", msg.to_owned())
}

fn too_large() -> WireError {
    (
        413,
        "Payload Too Large",
        "HTTP body exceeds 4 MiB limit".to_owned(),
    )
}
