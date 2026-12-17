use crate::daemon_auth::{default_token_path, load_or_create_token, DaemonAuthStore};
pub use crate::daemon_events::event_for_request;
use crate::daemon_http::handle_http_connection;
#[cfg(unix)]
use crate::daemon_unix::bind_unix_socket;
use fes2_engine::{AllowAllAuthorizer, Authorizer, Engine, EngineSession};
use fes2_model::{Capability, ErrorCode, FesError, Outcome, Principal, Request, RpcEnvelope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const DEFAULT_MAX_CONCURRENT_CONNECTIONS: usize = 64;
pub const DEFAULT_MAX_SSE_SUBSCRIBERS: usize = 32;

pub(crate) struct ConnectionPermit {
    counter: Arc<AtomicUsize>,
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) struct SsePermit {
    counter: Arc<AtomicUsize>,
}

impl Drop for SsePermit {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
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

pub struct DaemonConfig {
    pub cwd: PathBuf,
    pub bind: String,
    pub socket: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
    pub sync_interval_ms: u64,
    pub authorizer: Option<Arc<dyn Authorizer>>,
}

#[derive(Clone, Debug)]
pub struct SseEvent {
    pub name: &'static str,
    pub kb: Option<String>,
    pub data_json: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RpcWireRequest {
    pub cwd: PathBuf,
    #[serde(default)]
    pub principal: Option<Principal>,
    pub request: Request,
}

struct SseSubscriber {
    principal: Principal,
    kb_filter: Option<String>,
    tx: mpsc::Sender<SseEvent>,
}

pub(crate) struct DaemonState {
    pub session: Mutex<EngineSession>,
    pub authorizer: Arc<dyn Authorizer>,
    pub policy_auth: bool,
    pub kb_roots: Vec<PathBuf>,
    pub cwd: PathBuf,
    pub http_addr: SocketAddr,
    pub allowed_origins: Mutex<Vec<String>>,
    pub auth: DaemonAuthStore,
    subscribers: Mutex<Vec<SseSubscriber>>,
    active_connections: Arc<AtomicUsize>,
    max_connections: AtomicUsize,
    active_sse: Arc<AtomicUsize>,
    max_sse_subscribers: AtomicUsize,
    pub shutdown: AtomicBool,
}

impl DaemonState {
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
        let permit = SsePermit {
            counter: Arc::clone(&self.active_sse),
        };
        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(SseSubscriber {
                principal,
                kb_filter,
                tx,
            });
        }
        Some((rx, permit))
    }

    pub(crate) fn broadcast(&self, name: &'static str, kb: Option<String>, payload: Value) {
        let data_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
        let evt = SseEvent {
            name,
            kb,
            data_json,
        };
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.retain(|sub| {
                let kb_matches = sub
                    .kb_filter
                    .as_deref()
                    .is_none_or(|f| evt.kb.as_deref() == Some(f));
                if !kb_matches {
                    return true;
                }
                let allowed = evt
                    .kb
                    .as_deref()
                    .is_none_or(|k| self.authorizer.permits(&sub.principal, k, Capability::Read));
                if !allowed {
                    return true;
                }
                sub.tx.send(evt.clone()).is_ok()
            });
        }
    }

    pub(crate) fn execute_and_broadcast(
        &self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        let req_snapshot = request.clone();
        let outcome = {
            let mut session = self
                .session
                .lock()
                .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
            session.sync_for_request(principal, &request)?;
            session.execute_as(principal, request)?
        };
        if let Some((evt_name, evt_kb, payload)) = event_for_request(&req_snapshot, &outcome) {
            self.broadcast(evt_name, evt_kb, payload);
        }
        Ok(outcome)
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }
}

pub struct DaemonHandle {
    http_addr: SocketAddr,
    socket_path: Option<PathBuf>,
    token: String,
    token_file: PathBuf,
    library_name: String,
    state: Arc<DaemonState>,
    threads: Vec<JoinHandle<()>>,
}

impl DaemonHandle {
    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn issue_token(&self, actor: impl Into<String>) -> Result<String, FesError> {
        self.state.auth.issue_token(actor)
    }

    pub fn allow_origin(&self, origin: impl Into<String>) {
        if let Ok(mut guard) = self.state.allowed_origins.lock() {
            guard.push(origin.into());
        }
    }

    pub fn token_file(&self) -> &Path {
        &self.token_file
    }

    pub fn library_name(&self) -> &str {
        &self.library_name
    }

    pub fn request_shutdown(&self) {
        self.state.shutdown.store(true, Ordering::Relaxed);
    }

    /// Configures active connection and SSE subscriber caps for runtime or test tuning.
    pub fn set_concurrency_limits(&self, max_connections: usize, max_sse_subscribers: usize) {
        self.state
            .max_connections
            .store(max_connections.max(1), Ordering::Release);
        self.state
            .max_sse_subscribers
            .store(max_sse_subscribers.max(1), Ordering::Release);
    }

    pub fn active_connections(&self) -> usize {
        self.state.active_connections.load(Ordering::Acquire)
    }

    pub fn active_sse_subscribers(&self) -> usize {
        self.state.active_sse.load(Ordering::Acquire)
    }

    #[cfg(unix)]
    pub fn open_http_pair_stream(&self) -> Result<UnixStream, FesError> {
        let (client, mut server) = UnixStream::pair().map_err(|e| {
            FesError::new(ErrorCode::IoError, format!("UnixStream::pair failed: {e}"))
        })?;
        let Some(permit) = self.state.try_acquire_connection() else {
            let _ = server.set_write_timeout(Some(Duration::from_millis(200)));
            write_http_503(&mut server, "daemon connection limit reached; retry later");
            return Ok(client);
        };
        let state = Arc::clone(&self.state);
        thread::spawn(move || {
            let _permit = permit;
            crate::daemon_http::handle_unix_http_connection(server, state);
        });
        Ok(client)
    }

    pub fn shutdown(self) {
        self.state.shutdown.store(true, Ordering::Relaxed);
        for handle in self.threads {
            let _ = handle.join();
        }
        #[cfg(unix)]
        if let Some(sock) = &self.socket_path {
            let _ = std::fs::remove_file(sock);
        }
    }
}

pub fn start_daemon(cfg: DaemonConfig) -> Result<DaemonHandle, FesError> {
    let policy_auth = cfg.authorizer.is_some();
    let authorizer: Arc<dyn Authorizer> = cfg
        .authorizer
        .unwrap_or_else(|| Arc::new(AllowAllAuthorizer));
    let session = Engine::new(&cfg.cwd)
        .with_authorizer(Arc::clone(&authorizer))
        .open_session()?;
    let mut kb_roots = session.kb_roots();
    kb_roots.sort();
    kb_roots.dedup();
    let library_name = session.library_name().to_owned();
    let token_file = cfg.token_file.unwrap_or_else(default_token_path);
    let token = load_or_create_token(&token_file)?;

    let listener = TcpListener::bind(&cfg.bind).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed binding HTTP listener on '{}': {e}", cfg.bind),
        )
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("set_nonblocking failed: {e}")))?;
    let http_addr = listener
        .local_addr()
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("local_addr failed: {e}")))?;
    if !http_addr.ip().is_loopback() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "fes2 serve only binds loopback addresses (127.0.0.1, ::1, localhost), got '{}'",
                http_addr.ip()
            ),
        ));
    }

    #[cfg(unix)]
    let (unix_listener, socket_path) = bind_unix_socket(cfg.socket)?;
    #[cfg(not(unix))]
    let socket_path: Option<PathBuf> = None;

    let state = Arc::new(DaemonState {
        session: Mutex::new(session),
        authorizer,
        policy_auth,
        kb_roots,
        cwd: cfg.cwd,
        http_addr,
        allowed_origins: Mutex::new(Vec::new()),
        auth: DaemonAuthStore::new(token.clone()),
        subscribers: Mutex::new(Vec::new()),
        active_connections: Arc::new(AtomicUsize::new(0)),
        max_connections: AtomicUsize::new(DEFAULT_MAX_CONCURRENT_CONNECTIONS),
        active_sse: Arc::new(AtomicUsize::new(0)),
        max_sse_subscribers: AtomicUsize::new(DEFAULT_MAX_SSE_SUBSCRIBERS),
        shutdown: AtomicBool::new(false),
    });

    let mut threads = Vec::new();
    let http_state = Arc::clone(&state);
    threads.push(thread::spawn(move || {
        accept_http_loop(listener, http_state)
    }));

    #[cfg(unix)]
    if let Some(ul) = unix_listener {
        let unix_state = Arc::clone(&state);
        threads.push(thread::spawn(move || accept_unix_loop(ul, unix_state)));
    }

    let sync_ms = cfg.sync_interval_ms.max(50);
    let sync_state = Arc::clone(&state);
    threads.push(thread::spawn(move || sync_watch_loop(sync_state, sync_ms)));

    Ok(DaemonHandle {
        http_addr,
        socket_path,
        token,
        token_file,
        library_name,
        state,
        threads,
    })
}

pub fn run_serve(cfg: DaemonConfig) -> i32 {
    run_serve_with_compact(cfg, false)
}

pub fn run_serve_with_compact(cfg: DaemonConfig, compact_json: bool) -> i32 {
    let handle = match start_daemon(cfg) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("{err}");
            return err.code.exit_category().exit_code();
        }
    };
    let info = json!({
        "ok": true,
        "library": handle.library_name(),
        "url": format!("http://{}", handle.http_addr()),
        "socket": handle.socket_path().map(|p| p.display().to_string()),
        "token_file": handle.token_file().display().to_string(),
    });
    let line = if compact_json {
        serde_json::to_string(&info)
    } else {
        serde_json::to_string_pretty(&info)
    }
    .unwrap_or_default();
    let _ = crate::write_stdout_line(&line);
    while !handle.state.is_shutting_down() {
        thread::sleep(Duration::from_millis(200));
    }
    handle.shutdown();
    0
}

fn accept_http_loop(listener: TcpListener, state: Arc<DaemonState>) {
    while !state.is_shutting_down() {
        match listener.accept() {
            Ok((mut stream, _addr)) => {
                if let Some(permit) = state.try_acquire_connection() {
                    let conn_state = Arc::clone(&state);
                    thread::spawn(move || {
                        let _permit = permit;
                        handle_http_connection(stream, conn_state);
                    });
                } else {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    write_http_503(&mut stream, "daemon connection limit reached; retry later");
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
}

#[cfg(unix)]
fn accept_unix_loop(listener: UnixListener, state: Arc<DaemonState>) {
    while !state.is_shutting_down() {
        match listener.accept() {
            Ok((mut stream, _)) => {
                if let Some(permit) = state.try_acquire_connection() {
                    let conn_state = Arc::clone(&state);
                    thread::spawn(move || {
                        let _permit = permit;
                        handle_unix_connection(stream, conn_state);
                    });
                } else {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    let env = RpcEnvelope::failure(FesError::new(
                        ErrorCode::IoError,
                        "daemon connection limit reached; retry later",
                    ));
                    let _ = writeln!(
                        stream,
                        "{}",
                        serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
                    );
                    let _ = stream.flush();
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
}

#[cfg(unix)]
fn handle_unix_connection(stream: UnixStream, state: Arc<DaemonState>) {
    use std::io::Read;
    const MAX_UNIX_RPC_BYTES: usize = 4 * 1024 * 1024;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let Ok(read_n) = reader
        .by_ref()
        .take((MAX_UNIX_RPC_BYTES + 1) as u64)
        .read_line(&mut line)
    else {
        return;
    };
    if read_n == 0 || line.trim().is_empty() {
        return;
    }
    if read_n > MAX_UNIX_RPC_BYTES {
        let env = RpcEnvelope::failure(FesError::new(
            ErrorCode::InvalidArgument,
            "RPC request exceeds 4 MiB line limit",
        ));
        let _ = writeln!(
            writer,
            "{}",
            serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
        );
        let _ = writer.flush();
        return;
    }
    let resp_json = match serde_json::from_str::<RpcWireRequest>(&line) {
        Ok(wire) => {
            if matches!(
                wire.request,
                Request::Init(_) | Request::Feedback(_) | Request::Migrate(_)
            ) {
                let env = RpcEnvelope::failure(FesError::new(
                    ErrorCode::PermissionDenied,
                    "host filesystem operations ('init', 'migrate', 'feedback') are disabled over the daemon Unix socket; run locally via CLI",
                ));
                serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
            } else if !cwd_belongs_to_library(&wire.cwd, &state.kb_roots) {
                serde_json::to_string(&json!({ "library_mismatch": true }))
                    .unwrap_or_else(|_| "{\"library_mismatch\":true}".to_owned())
            } else {
                let principal = if state.policy_auth {
                    Principal::local("unix-local")
                } else {
                    match wire.principal {
                        Some(p) => Principal::local(p.actor),
                        None => Principal::local_default(),
                    }
                };
                let env = match state.execute_and_broadcast(&principal, wire.request) {
                    Ok(out) => RpcEnvelope::success(out),
                    Err(err) => RpcEnvelope::failure(err),
                };
                serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
            }
        }
        Err(err) => {
            let env = RpcEnvelope::failure(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid RPC wire request: {err}"),
            ));
            serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
        }
    };
    let _ = writeln!(writer, "{resp_json}");
    let _ = writer.flush();
}

#[cfg(unix)]
fn cwd_belongs_to_library(cwd: &Path, kb_roots: &[PathBuf]) -> bool {
    let cand = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    if kb_roots.iter().any(|r| cand.starts_with(r)) {
        return true;
    }
    let Ok(discovered) = fes2_engine::discover_library_roots(&cand) else {
        return false;
    };
    !discovered.is_empty() && discovered == kb_roots
}

fn sync_watch_loop(state: Arc<DaemonState>, interval_ms: u64) {
    let step = Duration::from_millis(interval_ms);
    while !state.is_shutting_down() {
        thread::sleep(step);
        if state.is_shutting_down() {
            break;
        }
        let counts = {
            let Ok(mut sess) = state.session.lock() else {
                continue;
            };
            sess.sync_all().ok()
        };
        if let Some((indexed, removed)) = counts {
            if indexed > 0 || removed > 0 {
                state.broadcast(
                    "fs.synced",
                    None,
                    json!({ "files_indexed": indexed, "files_removed": removed }),
                );
            }
        }
    }
}
