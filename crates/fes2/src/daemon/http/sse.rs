//! `GET /api/v2/events`: the server-sent event stream. A client resumes with `Last-Event-ID` or
//! `?since_seq=`, and a quiet stream gets `: ping` comments to stay open.

use crate::daemon::event_stream::{stream_live_events, write_replay_plan, Framing};
use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::http::wire::{write_json_response, HttpRequest, HttpStream};
use crate::daemon::limits::write_http_503_with_origin;
use crate::daemon::replay::ReplayCursor;
use crate::daemon::DaemonState;
use fes2_model::Principal;
use serde_json::json;
use std::io::Write;
use std::time::Duration;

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
    let mut last_sent_seq = sub.initial_seq;
    if !write_replay_plan(
        stream,
        Framing::ServerSentEvents,
        &sub.replay,
        &mut last_sent_seq,
    ) {
        return;
    }

    stream_live_events(
        stream,
        Framing::ServerSentEvents,
        &sub.rx,
        kb_filter.as_deref(),
        state,
        last_sent_seq,
    );
}

fn parse_replay_cursor(req: &HttpRequest) -> Result<Option<ReplayCursor>, String> {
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
    ReplayCursor::parse_str(cursor_str).map(Some).map_err(|_| {
        format!("invalid Last-Event-ID / since_seq '{cursor_str}'; expected u64 or '<epoch>:<seq>'")
    })
}
