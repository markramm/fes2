//! Writing the daemon's event stream to one subscriber: the replayed events it missed, then live
//! events as they happen, with a keepalive when the stream is quiet.
//!
//! The same stream goes out in two framings. HTTP clients get server-sent events; Unix-socket
//! clients get one JSON object per line. Every JSON line has an `op` naming what it is.

use crate::daemon::replay::ReplayPlan;
use crate::daemon::{DaemonState, SseEvent};
use serde_json::json;
use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Framing {
    /// `text/event-stream` for `GET /api/v2/events`.
    ServerSentEvents,
    /// One JSON object per line, for the Unix socket.
    #[cfg_attr(not(unix), allow(dead_code))]
    JsonLines,
}

impl Framing {
    fn event(self, evt: &SseEvent) -> String {
        match self {
            // An `id` would move the client's `Last-Event-ID`, so an event with no `seq` has none.
            Self::ServerSentEvents if evt.seq == 0 => {
                format!("event: {}\ndata: {}\n\n", evt.name, evt.data_json)
            }
            Self::ServerSentEvents => format!(
                "id: {}\nevent: {}\ndata: {}\n\n",
                evt.seq, evt.name, evt.data_json
            ),
            Self::JsonLines => format!("{}\n", evt.data_json),
        }
    }

    fn resync_required(self, latest_seq: u64, oldest_available: u64) -> String {
        let payload = json!({ "seq": latest_seq, "oldest_available": oldest_available });
        match self {
            Self::ServerSentEvents => {
                format!("id: {latest_seq}\nevent: stream.resync_required\ndata: {payload}\n\n")
            }
            Self::JsonLines => {
                let mut line = payload;
                line["op"] = json!("stream.resync_required");
                format!("{line}\n")
            }
        }
    }

    fn keepalive(self) -> &'static str {
        match self {
            Self::ServerSentEvents => ": ping\n\n",
            Self::JsonLines => "{\"op\":\"ping\"}\n",
        }
    }
}

fn send<W: Write>(stream: &mut W, text: &str) -> bool {
    stream.write_all(text.as_bytes()).is_ok() && stream.flush().is_ok()
}

/// Writes what a resuming subscriber missed. Returns `false` once the subscriber is gone.
pub(crate) fn write_replay_plan<W: Write>(
    stream: &mut W,
    framing: Framing,
    plan: &ReplayPlan,
    last_sent_seq: &mut u64,
) -> bool {
    match plan {
        ReplayPlan::UpToDate => true,
        ReplayPlan::Frames(frames) => {
            for evt in frames {
                if !send(stream, &framing.event(evt)) {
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
            if !send(
                stream,
                &framing.resync_required(*latest_seq, *oldest_available),
            ) {
                return false;
            }
            *last_sent_seq = *latest_seq;
            true
        }
    }
}

/// An event with no `seq` was never replayed, so it is always sent.
fn already_sent(evt: &SseEvent, last_sent_seq: u64) -> bool {
    evt.seq != 0 && evt.seq <= last_sent_seq
}

/// Writes live events until the subscriber disconnects or the daemon shuts down.
pub(crate) fn stream_live_events<W: Write>(
    stream: &mut W,
    framing: Framing,
    rx: &mpsc::Receiver<SseEvent>,
    kb_filter: Option<&str>,
    state: &DaemonState,
    mut last_sent_seq: u64,
) {
    let keepalive_interval = state.concurrency.sse_keepalive_interval();
    let mut last_write = Instant::now();
    let poll_slice = keepalive_interval.min(Duration::from_millis(200));
    while !state.is_shutting_down() {
        match rx.recv_timeout(poll_slice) {
            Ok(evt) => {
                if already_sent(&evt, last_sent_seq) {
                    continue;
                }
                if kb_filter.is_some_and(|kb| !evt.matches_kb_filter(kb)) {
                    continue;
                }
                if !send(stream, &framing.event(&evt)) {
                    break;
                }
                last_sent_seq = last_sent_seq.max(evt.seq);
                last_write = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_write.elapsed() >= keepalive_interval {
                    if !send(stream, framing.keepalive()) {
                        break;
                    }
                    last_write = Instant::now();
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{already_sent, Framing};
    use crate::daemon::events::DaemonEvent;
    use crate::daemon::replay::SseReplayBuffer;
    use serde_json::json;

    #[test]
    fn an_event_the_log_could_not_record_does_not_hide_the_next_one() {
        let mut buf = SseReplayBuffer::new(4);
        let event = || DaemonEvent::for_kb("entry.created", "kb".into(), json!({}));
        let logged = buf.record(event().with_seq(1));
        let unlogged = buf.record(event());
        let next = buf.record(event().with_seq(2));

        let mut last_sent = 0;
        for evt in [&logged, &unlogged, &next] {
            assert!(!already_sent(evt, last_sent), "{evt:?}");
            last_sent = last_sent.max(evt.seq);
        }
        assert_eq!(last_sent, 2);
        assert!(already_sent(&next, last_sent));

        let frame = Framing::ServerSentEvents.event(&unlogged);
        assert!(frame.starts_with("event: entry.created\ndata: "), "{frame}");
        assert!(frame.contains("\"seq\":null"), "{frame}");
    }
}
