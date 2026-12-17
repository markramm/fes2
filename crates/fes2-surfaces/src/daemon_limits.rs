use crate::daemon::SseEvent;
use crate::daemon_events::DaemonEvent;
use fes2_engine::Authorizer;
use fes2_model::{Capability, ErrorCode, FesError, Principal, RpcEnvelope};
use serde_json::json;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_MAX_CONCURRENT_CONNECTIONS: usize = 64;
pub const DEFAULT_MAX_SSE_SUBSCRIBERS: usize = 32;
const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

pub(crate) struct SseSubscriber {
    pub(crate) id: u64,
    pub(crate) principal: Principal,
    pub(crate) kb_filter: Option<String>,
    pub(crate) tx: mpsc::Sender<SseEvent>,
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
    subscribers: Arc<Mutex<Vec<SseSubscriber>>>,
}

impl Drop for SsePermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.retain(|s| s.id != self.sub_id);
        }
    }
}

pub(crate) struct DaemonConcurrency {
    subscribers: Arc<Mutex<Vec<SseSubscriber>>>,
    next_sub_id: AtomicU64,
    active_connections: Arc<AtomicUsize>,
    max_connections: AtomicUsize,
    active_sse: Arc<AtomicUsize>,
    max_sse_subscribers: AtomicUsize,
}

impl DaemonConcurrency {
    pub(crate) fn new() -> Self {
        Self {
            subscribers: Arc::new(Mutex::new(Vec::new())),
            next_sub_id: AtomicU64::new(1),
            active_connections: Arc::new(AtomicUsize::new(0)),
            max_connections: AtomicUsize::new(DEFAULT_MAX_CONCURRENT_CONNECTIONS),
            active_sse: Arc::new(AtomicUsize::new(0)),
            max_sse_subscribers: AtomicUsize::new(DEFAULT_MAX_SSE_SUBSCRIBERS),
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

    pub(crate) fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub(crate) fn active_sse_subscribers(&self) -> usize {
        self.active_sse.load(Ordering::Acquire)
    }

    pub(crate) fn registered_sse_subscribers(&self) -> usize {
        self.subscribers.lock().map_or(0, |g| g.len())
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

    pub(crate) fn try_subscribe(
        &self,
        principal: Principal,
        kb_filter: Option<String>,
    ) -> Option<(mpsc::Receiver<SseEvent>, SsePermit)> {
        if !try_increment_bounded(&self.active_sse, &self.max_sse_subscribers) {
            return None;
        }
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let permit = SsePermit {
            sub_id,
            counter: Arc::clone(&self.active_sse),
            subscribers: Arc::clone(&self.subscribers),
        };
        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(SseSubscriber {
                id: sub_id,
                principal,
                kb_filter,
                tx,
            });
        }
        Some((rx, permit))
    }

    pub(crate) fn broadcast(&self, authorizer: &dyn Authorizer, event: DaemonEvent) {
        if event.required_kbs.is_empty() {
            return;
        }
        let data_json = serde_json::to_string(&event.payload).unwrap_or_else(|_| "{}".to_owned());
        let evt = SseEvent {
            name: event.name,
            kb: event.kb,
            required_kbs: event.required_kbs,
            data_json,
        };
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.retain(|sub| {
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
    let body = serde_json::to_vec(&json!({ "error": msg })).unwrap_or_else(|_| b"{}".to_vec());
    let hdr = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nRetry-After: 1\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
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

pub(crate) fn stream_sse_loop<W: Write>(
    stream: &mut W,
    rx: &mpsc::Receiver<SseEvent>,
    kb_filter: Option<&str>,
    shutdown: &AtomicBool,
) {
    let mut last_write = Instant::now();
    while !shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(evt) => {
                if let Some(expected_kb) = kb_filter {
                    if !evt.matches_kb_filter(expected_kb) {
                        continue;
                    }
                }
                let frame = format!("event: {}\ndata: {}\n\n", evt.name, evt.data_json);
                if stream.write_all(frame.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
                last_write = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if last_write.elapsed() >= SSE_KEEPALIVE_INTERVAL {
                    if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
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
    use super::DaemonConcurrency;
    use crate::daemon_events::DaemonEvent;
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
        let sub = conc.try_subscribe(Principal::local("t"), None);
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
        let Some((rx_reader, _p1)) = conc.try_subscribe(Principal::token("reader"), None) else {
            return;
        };
        let Some((rx_admin, _p2)) = conc.try_subscribe(Principal::token("admin"), None) else {
            return;
        };

        // Empty required_kbs must never be delivered even under AllowAllAuthorizer.
        conc.broadcast(
            &AllowAllAuthorizer,
            DaemonEvent::for_kbs("commit.created", Vec::new(), json!({"secret": true})),
        );
        assert!(rx_reader.try_recv().is_err());
        assert!(rx_admin.try_recv().is_err());

        // Multi-KB event touching public + secret must be withheld from reader, delivered to admin.
        conc.broadcast(
            &PublicOnlyAuth,
            DaemonEvent::for_kbs(
                "commit.created",
                vec!["public".into(), "secret".into()],
                json!({"committed_kbs": ["public", "secret"]}),
            ),
        );
        assert!(rx_reader.try_recv().is_err());
        let admin_evt = rx_admin.try_recv();
        assert!(admin_evt.is_ok());
    }
}
