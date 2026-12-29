//! Caps on concurrent connections and event-stream subscribers, and the hub that sends each event
//! to the subscribers allowed to see it. A caller over a cap gets `503` over HTTP or a retryable
//! error over the Unix socket.

use crate::daemon::events::DaemonEvent;
use crate::daemon::http::cors::append_cors_headers;
use crate::daemon::replay::{
    ReplayPlan, RingReplaySnapshot, SseReplayBuffer, DEFAULT_SSE_REPLAY_CAPACITY,
};
use crate::daemon::SseEvent;
use fes2_engine::Authorizer;
use fes2_model::{Capability, Principal};
#[cfg(unix)]
use fes2_model::{ErrorCode, FesError, RpcEnvelope};
use serde_json::json;
use std::io::Write;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_MAX_CONCURRENT_CONNECTIONS: usize = 64;
pub const DEFAULT_MAX_SSE_SUBSCRIBERS: usize = 32;
pub const DEFAULT_SSE_KEEPALIVE_MS: u64 = 15_000;

pub(crate) struct SseSubscriber {
    pub(crate) id: u64,
    pub(crate) principal: Principal,
    pub(crate) kb_filter: Option<String>,
    pub(crate) tx: mpsc::Sender<SseEvent>,
}

pub(crate) struct SseHub {
    pub(crate) replay: SseReplayBuffer,
    pub(crate) subscribers: Vec<SseSubscriber>,
}

pub(crate) struct ConnectionPermit {
    counter: Arc<AtomicUsize>,
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct SsePermit {
    sub_id: u64,
    counter: Arc<AtomicUsize>,
    hub: Arc<Mutex<SseHub>>,
}

impl Drop for SsePermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.hub.lock() {
            guard.subscribers.retain(|s| s.id != self.sub_id);
        }
    }
}

pub(crate) struct SseSubscription {
    pub(crate) replay: ReplayPlan,
    pub(crate) initial_seq: u64,
    pub(crate) rx: mpsc::Receiver<SseEvent>,
    pub(crate) _permit: SsePermit,
}

pub(crate) struct PendingSubscription {
    pub(crate) ring: Option<RingReplaySnapshot>,
    pub(crate) rx: mpsc::Receiver<SseEvent>,
    pub(crate) permit: SsePermit,
}

pub(crate) struct DaemonConcurrency {
    hub: Arc<Mutex<SseHub>>,
    next_sub_id: AtomicU64,
    active_connections: Arc<AtomicUsize>,
    max_connections: AtomicUsize,
    active_sse: Arc<AtomicUsize>,
    max_sse_subscribers: AtomicUsize,
    sse_keepalive_ms: AtomicU64,
}

impl DaemonConcurrency {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn new() -> Self {
        Self::new_with_startup_seq(0)
    }

    pub(crate) fn new_with_startup_seq(startup_seq: u64) -> Self {
        Self {
            hub: Arc::new(Mutex::new(SseHub {
                replay: SseReplayBuffer::new_with_startup_seq(
                    DEFAULT_SSE_REPLAY_CAPACITY,
                    startup_seq,
                ),
                subscribers: Vec::new(),
            })),
            next_sub_id: AtomicU64::new(1),
            active_connections: Arc::new(AtomicUsize::new(0)),
            max_connections: AtomicUsize::new(DEFAULT_MAX_CONCURRENT_CONNECTIONS),
            active_sse: Arc::new(AtomicUsize::new(0)),
            max_sse_subscribers: AtomicUsize::new(DEFAULT_MAX_SSE_SUBSCRIBERS),
            sse_keepalive_ms: AtomicU64::new(DEFAULT_SSE_KEEPALIVE_MS),
        }
    }

    pub(crate) fn set_limits(&self, max_connections: usize, max_sse_subscribers: usize) {
        let clamped_conn = max_connections.max(1);
        let clamped_sse = if clamped_conn > 1 {
            max_sse_subscribers.clamp(1, clamped_conn - 1)
        } else {
            1
        };
        self.max_connections.store(clamped_conn, Ordering::Release);
        self.max_sse_subscribers
            .store(clamped_sse, Ordering::Release);
    }

    pub(crate) fn set_sse_keepalive_interval(&self, dur: Duration) {
        let ms = u64::try_from(dur.as_millis()).unwrap_or(u64::MAX).max(10);
        self.sse_keepalive_ms.store(ms, Ordering::Release);
    }

    pub(crate) fn sse_keepalive_interval(&self) -> Duration {
        Duration::from_millis(self.sse_keepalive_ms.load(Ordering::Acquire))
    }

    pub(crate) fn set_sse_replay_capacity(&self, capacity: usize) {
        if let Ok(mut guard) = self.hub.lock() {
            guard.replay.set_capacity(capacity);
        }
    }

    pub(crate) fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub(crate) fn active_sse_subscribers(&self) -> usize {
        self.active_sse.load(Ordering::Acquire)
    }

    pub(crate) fn registered_sse_subscribers(&self) -> usize {
        self.hub.lock().map_or(0, |g| g.subscribers.len())
    }

    pub(crate) fn try_acquire_connection(&self) -> Option<ConnectionPermit> {
        if try_increment_bounded(&self.active_connections, &self.max_connections) {
            Some(ConnectionPermit {
                counter: Arc::clone(&self.active_connections),
            })
        } else {
            None
        }
    }

    /// Atomically registers a subscriber on the live hub and captures an in-memory replay
    /// snapshot so any events broadcast after registration are buffered in `rx` while the caller
    /// consults the SQLite change log without holding the hub lock.
    pub(crate) fn try_register_subscriber(
        &self,
        authorizer: &dyn Authorizer,
        principal: Principal,
        kb_filter: Option<String>,
        since_seq: Option<u64>,
    ) -> Option<PendingSubscription> {
        if !try_increment_bounded(&self.active_sse, &self.max_sse_subscribers) {
            return None;
        }
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let permit = SsePermit {
            sub_id,
            counter: Arc::clone(&self.active_sse),
            hub: Arc::clone(&self.hub),
        };
        let (tx, rx) = mpsc::channel();
        let ring = if let Ok(mut guard) = self.hub.lock() {
            let snap = since_seq.map(|seq| {
                guard
                    .replay
                    .snapshot_replay(seq, authorizer, &principal, kb_filter.as_deref())
            });
            guard.subscribers.push(SseSubscriber {
                id: sub_id,
                principal,
                kb_filter,
                tx,
            });
            snap
        } else {
            None
        };
        Some(PendingSubscription { ring, rx, permit })
    }

    pub(crate) fn broadcast(&self, authorizer: &dyn Authorizer, event: DaemonEvent) {
        if event.required_kbs.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.hub.lock() {
            let evt = guard.replay.record(event);
            guard.subscribers.retain(|sub| {
                let allowed = evt
                    .required_kbs
                    .iter()
                    .all(|k| authorizer.permits(&sub.principal, k, Capability::Read));
                if !allowed {
                    return true;
                }
                let kb_matches = sub
                    .kb_filter
                    .as_deref()
                    .is_none_or(|f| evt.matches_kb_filter(f));
                if !kb_matches {
                    return true;
                }
                sub.tx.send(evt.clone()).is_ok()
            });
        }
    }
}

fn try_increment_bounded(counter: &AtomicUsize, limit: &AtomicUsize) -> bool {
    let cap = limit.load(Ordering::Acquire);
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= cap {
            return false;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(actual) => cur = actual,
        }
    }
}

pub(crate) fn write_http_503<W: Write>(stream: &mut W, msg: &str) {
    write_http_503_with_origin(stream, msg, None);
}

pub(crate) fn write_http_503_with_origin<W: Write>(
    stream: &mut W,
    msg: &str,
    validated_origin: Option<&str>,
) {
    let body = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_else(|_| b"{}".to_vec());
    let mut hdr = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 1\r\nCache-Control: no-store\r\n{}: {}\r\n",
        body.len(),
        fes2_model::HTTP_API_VERSION_HEADER,
        fes2_model::HTTP_API_VERSION,
    );
    append_cors_headers(&mut hdr, validated_origin);
    hdr.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

#[cfg(unix)]
pub(crate) fn write_unix_retryable_overload<W: Write>(stream: &mut W, msg: &str) {
    let env = RpcEnvelope::failure(FesError::new(ErrorCode::IoError, msg).with_retryable(true));
    let _ = writeln!(
        stream,
        "{}",
        serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
    );
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::DaemonConcurrency;
    use crate::daemon::events::DaemonEvent;
    use fes2_engine::{AllowAllAuthorizer, Authorizer};
    use fes2_model::{Capability, Principal};
    use serde_json::json;

    struct PublicOnlyAuth;

    impl Authorizer for PublicOnlyAuth {
        fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
            principal.actor == "admin" || (kb == "public" && matches!(cap, Capability::Read))
        }
    }

    #[test]
    fn sse_permit_drop_removes_subscriber_without_broadcast() {
        let conc = DaemonConcurrency::new();
        conc.set_limits(3, 5);
        let sub =
            conc.try_register_subscriber(&AllowAllAuthorizer, Principal::local("t"), None, None);
        assert!(sub.is_some());
        assert_eq!(conc.active_sse_subscribers(), 1);
        assert_eq!(conc.registered_sse_subscribers(), 1);
        drop(sub);
        assert_eq!(conc.active_sse_subscribers(), 0);
        assert_eq!(conc.registered_sse_subscribers(), 0);
    }

    #[test]
    fn broadcast_fails_closed_on_empty_required_kbs_and_requires_all_kbs() {
        let conc = DaemonConcurrency::new();
        let Some(sub_reader) =
            conc.try_register_subscriber(&PublicOnlyAuth, Principal::token("reader"), None, None)
        else {
            return;
        };
        let Some(sub_admin) =
            conc.try_register_subscriber(&PublicOnlyAuth, Principal::token("admin"), None, None)
        else {
            return;
        };

        conc.broadcast(
            &AllowAllAuthorizer,
            DaemonEvent::for_kbs("commit.created", Vec::new(), json!({"secret": true})),
        );
        assert!(sub_reader.rx.try_recv().is_err());
        assert!(sub_admin.rx.try_recv().is_err());

        conc.broadcast(
            &PublicOnlyAuth,
            DaemonEvent::for_kbs(
                "commit.created",
                vec!["public".into(), "secret".into()],
                json!({"committed_kbs": ["public", "secret"]}),
            ),
        );
        assert!(sub_reader.rx.try_recv().is_err());
        let admin_evt = sub_admin.rx.try_recv();
        assert!(admin_evt.is_ok());
    }
}
