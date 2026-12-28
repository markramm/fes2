//! `GET /api/v2/events`: the server-sent event stream. A client resumes with `Last-Event-ID` or
//! `?since_seq=`, and a quiet stream gets `: ping` comments to stay open.

use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::http::wire::{write_json_response, HttpRequest, HttpStream};
use crate::daemon::limits::write_http_503_with_origin;
use crate::daemon::replay::ReplayPlan;
use crate::daemon::{DaemonState, SseEvent};
use fes2_model::Principal;
use serde_json::json;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(crate) fn handle_sse(
    stream: &mut HttpStream,
    req: &HttpRequest,
    state: &DaemonState,
    principal: Principal,
    validated_origin: Option<&str>,
) {
    let kb_filter = req
        .query
        .get("kb")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let since_seq = match parse_replay_cursor(req) {
        Ok(cursor) => cursor,
        Err(msg) => {
            write_json_response(
                stream,
                400,
                "Bad Request",
                &json!({ "error": msg }),
                None,
                validated_origin,
            );
            return;
        }
    };
    let Some(sub) = state.try_subscribe_with_replay(principal, kb_filter.clone(), since_seq) else {
        write_http_503_with_origin(
            stream,
            "daemon SSE subscriber limit reached; retry later",
            validated_origin,
        );
        return;
    };

    let mut hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\n{}: {}\r\n",
        fes2_model::HTTP_API_VERSION_HEADER,
        fes2_model::HTTP_API_VERSION,
    );
    append_cors_headers(&mut hdr, validated_origin);
    hdr.push_str("Connection: close\r\n\r\n: connected\n\n");
    if stream.write_all(hdr.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut last_sent_seq = 0u64;
    if !write_replay_plan(stream, &sub.replay, &mut last_sent_seq) {
        return;
    }

    let keepalive = state.concurrency.sse_keepalive_interval();
    stream_sse_loop(
        stream,
        &sub.rx,
        kb_filter.as_deref(),
        &state.shutdown,
        keepalive,
        last_sent_seq,
    );
}

fn parse_replay_cursor(req: &HttpRequest) -> Result<Option<u64>, String> {
    let raw = req
        .headers
        .get("last-event-id")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.query
                .get("since_seq")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
        });
    let Some(cursor_str) = raw else {
        return Ok(None);
    };
    cursor_str
        .parse::<u64>()
        .map(Some)
        .map_err(|_| format!("invalid Last-Event-ID / since_seq '{cursor_str}'; expected u64"))
}

fn write_replay_plan<W: Write>(stream: &mut W, plan: &ReplayPlan, last_sent_seq: &mut u64) -> bool {
    match plan {
        ReplayPlan::UpToDate => true,
        ReplayPlan::Frames(frames) => {
            for evt in frames {
                let frame = format_sse_frame(evt);
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    return false;
                }
                *last_sent_seq = (*last_sent_seq).max(evt.seq);
            }
            true
        }
        ReplayPlan::ResyncRequired {
            latest_seq,
            oldest_available,
        } => {
            let payload = json!({
                "seq": latest_seq,
                "oldest_available": oldest_available,
            });
            let frame =
                format!("id: {latest_seq}\nevent: stream.resync_required\ndata: {payload}\n\n");
            if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                return false;
            }
            *last_sent_seq = *latest_seq;
            true
        }
    }
}

fn format_sse_frame(evt: &SseEvent) -> String {
    format!(
        "id: {}\nevent: {}\ndata: {}\n\n",
        evt.seq, evt.name, evt.data_json
    )
}

fn stream_sse_loop<W: Write>(
    stream: &mut W,
    rx: &mpsc::Receiver<SseEvent>,
    kb_filter: Option<&str>,
    shutdown: &AtomicBool,
    keepalive_interval: Duration,
    mut last_sent_seq: u64,
) {
    let mut last_write = Instant::now();
    let poll_slice = keepalive_interval.min(Duration::from_millis(200));
    while !shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(poll_slice) {
            Ok(evt) => {
                if evt.seq <= last_sent_seq {
                    continue;
                }
                if let Some(expected_kb) = kb_filter {
                    if !evt.matches_kb_filter(expected_kb) {
                        continue;
                    }
                }
                let frame = format_sse_frame(&evt);
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
                last_sent_seq = evt.seq;
                last_write = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_write.elapsed() >= keepalive_interval {
                    if stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err() {
                        break;
                    }
                    last_write = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}
