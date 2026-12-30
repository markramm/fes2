//! How a request states the length of its body, and the reader for `Transfer-Encoding: chunked`.

use crate::daemon::http::wire::{MAX_BODY_BYTES, MAX_HEADER_BYTES};
use std::collections::BTreeMap;
use std::io::{BufRead, ErrorKind, Read};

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

/// Appends `len` bytes to `body`, which may not grow past the body limit. Memory is taken as the
/// bytes arrive: `len` is only the sender's claim, made before anyone has checked its token.
fn read_data<R: BufRead>(reader: &mut R, body: &mut Vec<u8>, len: usize) -> Result<(), WireError> {
    if len > MAX_BODY_BYTES - body.len() {
        return Err(too_large());
    }
    let read = reader
        .by_ref()
        .take(len as u64)
        .read_to_end(body)
        .map_err(|e| read_failed(&e))?;
    if read < len {
        return Err(bad_request("incomplete HTTP body: unexpected EOF"));
    }
    Ok(())
}

/// Reads one line of chunk framing, which must end in CRLF within `limit` bytes.
fn read_line<R: BufRead>(reader: &mut R, limit: usize) -> Result<Vec<u8>, WireError> {
    let mut line = Vec::new();
    reader
        .by_ref()
        .take(limit as u64)
        .read_until(b'\n', &mut line)
        .map_err(|e| read_failed(&e))?;
    if line.ends_with(b"\r\n") {
        Ok(line)
    } else if line.len() < limit && !line.ends_with(b"\n") {
        Err(bad_request("incomplete HTTP body: unexpected EOF"))
    } else {
        Err(bad_request("malformed or oversized HTTP chunk framing"))
    }
}

/// A read timeout is reported as `WouldBlock` on Unix and `TimedOut` on Windows.
fn read_failed(err: &std::io::Error) -> WireError {
    if [ErrorKind::WouldBlock, ErrorKind::TimedOut].contains(&err.kind()) {
        return (
            408,
            "Request Timeout",
            "timed out waiting for the rest of the HTTP body".to_owned(),
        );
    }
    bad_request(&format!("incomplete HTTP body: {err}"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Error};

    /// A client that sends `sent`, then nothing more until the socket's read timeout.
    struct Stalled<'a> {
        sent: &'a [u8],
        kind: ErrorKind,
    }

    impl Read for Stalled<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.sent.is_empty() {
                return Err(Error::from(self.kind));
            }
            self.sent.read(buf)
        }
    }

    #[test]
    fn a_claimed_length_takes_no_memory_before_the_bytes_arrive() {
        let mut body = Vec::new();
        let mut reader: &[u8] = b"abc";
        let err = read_data(&mut reader, &mut body, MAX_BODY_BYTES).unwrap_err();
        assert_eq!(err.0, 400, "{err:?}");
        assert!(body.capacity() < 64 * 1024, "{} bytes", body.capacity());
    }

    #[test]
    fn a_body_is_read_up_to_its_length_and_no_further() {
        let mut reader: &[u8] = b"abcdef";
        let body = read_body(&mut reader, BodyFraming::Length(4)).unwrap();
        assert_eq!((body.as_slice(), reader), (&b"abcd"[..], &b"ef"[..]));
    }

    #[test]
    fn a_stalled_body_gets_408() {
        let cases: [(BodyFraming, &[u8]); 4] = [
            (BodyFraming::Length(9), b"abc"),
            (BodyFraming::Chunked, b""),
            (BodyFraming::Chunked, b"9\r\nabc"),
            (BodyFraming::Chunked, b"3\r\nabc\r\n0\r\n"),
        ];
        for kind in [ErrorKind::WouldBlock, ErrorKind::TimedOut] {
            for (framing, sent) in cases {
                let mut reader = BufReader::new(Stalled { sent, kind });
                let (status, reason, msg) = read_body(&mut reader, framing).unwrap_err();
                assert_eq!((status, reason), (408, "Request Timeout"), "{msg}");
                assert_eq!(msg, "timed out waiting for the rest of the HTTP body");
            }
        }
    }
}
