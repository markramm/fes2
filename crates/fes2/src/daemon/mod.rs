//! `fes serve`: one warm engine session behind loopback HTTP, server-sent events and an optional
//! Unix socket.

pub(crate) mod auth;
pub(crate) mod banner;
pub(crate) mod client;
pub(crate) mod event_stream;
pub(crate) mod events;
pub mod http;
pub(crate) mod limits;
pub mod registry;
pub(crate) mod replay;
#[cfg(unix)]
pub(crate) mod unix;
#[cfg(unix)]
pub(crate) mod unix_session;
pub mod watch;
pub(crate) mod watch_leases;

use crate::cli::args::OutputFormat;
use crate::daemon::auth::{default_token_path, load_or_create_token, DaemonAuthStore};
pub use crate::daemon::banner::ServeRunOptions;
use crate::daemon::banner::{format_serve_startup_output, launch_browser_best_effort};
pub use crate::daemon::events::{event_for_request, DaemonEvent};
use crate::daemon::http::cors::{validate_allowed_origins, validate_loopback_origin};
use crate::daemon::http::handle_http_connection;
#[cfg(unix)]
use crate::daemon::limits::write_unix_retryable_overload;
use crate::daemon::limits::{write_http_503, ConnectionPermit, DaemonConcurrency, SseSubscription};
pub use crate::daemon::limits::{
    DEFAULT_MAX_CONCURRENT_CONNECTIONS, DEFAULT_MAX_SSE_SUBSCRIBERS, DEFAULT_SSE_KEEPALIVE_MS,
};
use crate::daemon::registry::{
    register_daemon_for_handle, registry_path_for_token_file, DaemonRegistryGuard,
};
pub use crate::daemon::replay::DEFAULT_SSE_REPLAY_CAPACITY;
#[cfg(unix)]
use crate::daemon::unix::bind_unix_socket;
#[cfg(unix)]
use crate::daemon::unix_session::handle_unix_connection;
use crate::daemon::watch::{arm_kb_watcher, run_watch_loop};
use fes2_engine::{
    is_read_only_request, AllowAllAuthorizer, Authorizer, Engine, EngineReadSession, EngineSession,
};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request};
#[cfg(unix)]
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, TcpListener};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct DaemonConfig {
    pub cwd: PathBuf,
    pub cache_dir: Option<PathBuf>,
    pub bind: String,
    pub socket: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
    pub sync_interval_ms: u64,
    pub authorizer: Option<Arc<dyn Authorizer>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SseEvent {
    pub seq: u64,
    pub name: &'static str,
    pub kb: Option<String>,
    pub required_kbs: Vec<String>,
    pub data_json: String,
}

impl SseEvent {
    pub(crate) fn matches_kb_filter(&self, expected_kb: &str) -> bool {
        self.kb.as_deref() == Some(expected_kb)
            || self.required_kbs.iter().any(|k| k == expected_kb)
    }
}

#[cfg(unix)]
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RpcWireRequest {
    pub cwd: PathBuf,
    #[serde(default)]
    pub explicit_cwd: bool,
    #[serde(default)]
    pub principal: Option<Principal>,
    #[serde(default)]
    pub library_override: Option<String>,
    /// Echoed back on the response so a client can match answers to requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<serde_json::Value>,
    pub request: Request,
}

pub(crate) struct DaemonState {
    pub session: Mutex<EngineSession>,
    pub read_session: EngineReadSession,
    pub authorizer: Arc<dyn Authorizer>,
    // Read only by the Unix-socket RPC path.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub policy_auth: bool,
    pub library_name: String,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub kb_roots: Vec<PathBuf>,
    pub cwd: PathBuf,
    pub http_addr: SocketAddr,
    pub bind_host_is_localhost: bool,
    pub allowed_origins: Mutex<Vec<String>>,
    pub auth: DaemonAuthStore,
    pub concurrency: DaemonConcurrency,
    pub shutdown: AtomicBool,
}

impl DaemonState {
    pub(crate) fn try_acquire_connection(&self) -> Option<ConnectionPermit> {
        self.concurrency.try_acquire_connection()
    }

    pub(crate) fn try_subscribe_with_replay(
        &self,
        principal: Principal,
        kb_filter: Option<String>,
        since_seq: Option<u64>,
    ) -> Option<SseSubscription> {
        self.concurrency.try_subscribe_with_replay(
            self.authorizer.as_ref(),
            principal,
            kb_filter,
            since_seq,
        )
    }

    pub(crate) fn broadcast(&self, event: DaemonEvent) {
        self.concurrency.broadcast(self.authorizer.as_ref(), event);
    }

    pub(crate) fn execute_and_broadcast(
        &self,
        principal: &Principal,
        request: Request,
    ) -> Result<Outcome, FesError> {
        if is_read_only_request(&request) {
            return self.read_session.execute_as(principal, request);
        }
        let req_snapshot = request.clone();
        let (found_on_disk, outcome) = {
            let mut session = self
                .session
                .lock()
                .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
            let found = session.sync_for_request_per_kb(principal, &request)?;
            (found, session.execute_as(principal, request)?)
        };
        watch::broadcast_external_changes(self, found_on_disk);
        if let Some(event) = event_for_request(&req_snapshot, &outcome) {
            self.broadcast(event.with_actor(principal.actor.clone()));
        }
        Ok(outcome)
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }
}

pub struct DaemonHandle {
    http_addr: SocketAddr,
    bind_host_is_localhost: bool,
    socket_path: Option<PathBuf>,
    token: String,
    token_file: PathBuf,
    library_name: String,
    state: Arc<DaemonState>,
    threads: Vec<JoinHandle<()>>,
    _registry_guard: Option<DaemonRegistryGuard>,
}

impl DaemonHandle {
    pub fn http_addr(&self) -> SocketAddr {
        self.http_addr
    }

    pub fn display_url(&self) -> String {
        if self.bind_host_is_localhost {
            format!("http://localhost:{}", self.http_addr.port())
        } else {
            format!("http://{}", self.http_addr)
        }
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
        let raw = origin.into();
        if let Ok(validated) = validate_loopback_origin(&raw) {
            if let Ok(mut guard) = self.state.allowed_origins.lock() {
                if !guard.contains(&validated) {
                    guard.push(validated);
                }
            }
        }
    }

    pub fn set_sse_keepalive_interval(&self, interval: Duration) {
        self.state.concurrency.set_sse_keepalive_interval(interval);
    }

    pub fn set_sse_replay_capacity(&self, capacity: usize) {
        self.state.concurrency.set_sse_replay_capacity(capacity);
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
    /// Clamps `max_sse_subscribers` strictly below `max_connections` when `max_connections > 1`.
    pub fn set_concurrency_limits(&self, max_connections: usize, max_sse_subscribers: usize) {
        self.state
            .concurrency
            .set_limits(max_connections, max_sse_subscribers);
    }

    pub fn active_connections(&self) -> usize {
        self.state.concurrency.active_connections()
    }

    pub fn active_sse_subscribers(&self) -> usize {
        self.state.concurrency.active_sse_subscribers()
    }

    pub fn registered_sse_subscribers(&self) -> usize {
        self.state.concurrency.registered_sse_subscribers()
    }

    pub fn read_session(&self) -> EngineReadSession {
        self.state.read_session.clone()
    }

    /// Runs `f` while holding the daemon's serialized write/sync session lock.
    pub fn with_write_session_lock<T, F>(&self, f: F) -> Result<T, FesError>
    where
        F: FnOnce(&mut EngineSession) -> T,
    {
        let mut guard = self
            .state
            .session
            .lock()
            .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
        Ok(f(&mut guard))
    }

    #[cfg(unix)]
    fn open_pair_stream_with<F>(&self, is_http: bool, handler: F) -> Result<UnixStream, FesError>
    where
        F: FnOnce(UnixStream, Arc<DaemonState>) + Send + 'static,
    {
        let (client, mut server) = UnixStream::pair().map_err(|e| {
            FesError::new(ErrorCode::IoError, format!("UnixStream::pair failed: {e}"))
        })?;
        let write_overload = |sock: &mut UnixStream, msg: &str| {
            if is_http {
                write_http_503(sock, msg);
            } else {
                write_unix_retryable_overload(sock, msg);
            }
        };
        let Some(permit) = self.state.try_acquire_connection() else {
            let _ = server.set_write_timeout(Some(Duration::from_millis(200)));
            write_overload(&mut server, "daemon connection limit reached; retry later");
            return Ok(client);
        };
        let fallback = server.try_clone().ok();
        let state = Arc::clone(&self.state);
        if thread::Builder::new()
            .spawn(move || {
                let _permit = permit;
                handler(server, state);
            })
            .is_err()
        {
            if let Some(mut fb) = fallback {
                let _ = fb.set_write_timeout(Some(Duration::from_millis(200)));
                write_overload(&mut fb, "daemon worker thread limit reached; retry later");
            }
        }
        Ok(client)
    }

    #[cfg(unix)]
    pub fn open_http_pair_stream(&self) -> Result<UnixStream, FesError> {
        self.open_pair_stream_with(true, crate::daemon::http::handle_unix_http_connection)
    }

    #[cfg(unix)]
    pub fn open_unix_pair_stream(&self) -> Result<UnixStream, FesError> {
        self.open_pair_stream_with(false, handle_unix_connection)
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
    start_daemon_with_origins(cfg, &[])
}

fn bind_loopback_http_listener(
    bind: &str,
    validated_origins: &mut Vec<String>,
) -> Result<(TcpListener, SocketAddr, bool), FesError> {
    let bind_host_is_localhost = bind.trim().to_ascii_lowercase().starts_with("localhost:");
    let listener = TcpListener::bind(bind).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed binding HTTP listener on '{bind}': {e}"),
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
    if bind_host_is_localhost {
        let localhost_origin = format!("http://localhost:{}", http_addr.port());
        if !validated_origins.contains(&localhost_origin) {
            validated_origins.push(localhost_origin);
        }
    }
    Ok((listener, http_addr, bind_host_is_localhost))
}

pub fn start_daemon_with_origins(
    cfg: DaemonConfig,
    raw_allowed_origins: &[String],
) -> Result<DaemonHandle, FesError> {
    let mut validated_origins = validate_allowed_origins(raw_allowed_origins)?;
    let policy_auth = cfg.authorizer.is_some();
    let authorizer: Arc<dyn Authorizer> = cfg
        .authorizer
        .unwrap_or_else(|| Arc::new(AllowAllAuthorizer));
    let mut engine = Engine::new(&cfg.cwd).with_authorizer(Arc::clone(&authorizer));
    if let Some(cache_dir) = &cfg.cache_dir {
        engine = engine.with_cache_dir(cache_dir);
    }
    let session = engine.open_session()?;
    let read_session = session.open_read_session()?;
    let armed_watcher = arm_kb_watcher(&session.kb_root_map(), session.cache_dir());
    let mut kb_roots = session.kb_roots();
    kb_roots.sort();
    kb_roots.dedup();
    let library_name = session.library_name().to_owned();
    let token_file = match cfg.token_file {
        Some(path) => path,
        None => default_token_path()?,
    };
    let token = load_or_create_token(&token_file)?;
    let (listener, http_addr, bind_host_is_localhost) =
        bind_loopback_http_listener(&cfg.bind, &mut validated_origins)?;

    #[cfg(unix)]
    let (unix_listener, socket_path) = bind_unix_socket(cfg.socket)?;
    #[cfg(not(unix))]
    let socket_path: Option<PathBuf> = None;

    let state = Arc::new(DaemonState {
        session: Mutex::new(session),
        read_session,
        authorizer,
        policy_auth,
        library_name: library_name.clone(),
        kb_roots,
        cwd: cfg.cwd,
        http_addr,
        bind_host_is_localhost,
        allowed_origins: Mutex::new(validated_origins),
        auth: DaemonAuthStore::new(token.clone()),
        concurrency: DaemonConcurrency::new(),
        shutdown: AtomicBool::new(false),
    });

    let mut threads = Vec::with_capacity(3);
    let http_state = Arc::clone(&state);
    threads.push(thread::spawn(move || {
        accept_http_loop(listener, http_state)
    }));
    #[cfg(unix)]
    if let Some(ul) = unix_listener {
        let unix_state = Arc::clone(&state);
        threads.push(thread::spawn(move || accept_unix_loop(ul, unix_state)));
    }
    let sync_state = Arc::clone(&state);
    let fallback_ms = cfg.sync_interval_ms;
    threads.push(thread::spawn(move || {
        run_watch_loop(sync_state, armed_watcher, fallback_ms)
    }));

    let registry_path = registry_path_for_token_file(&token_file);
    let registry_guard = register_daemon_for_handle(
        registry_path,
        &library_name,
        &state.cwd,
        &http_addr.to_string(),
        socket_path.as_deref(),
        &token_file,
    );

    Ok(DaemonHandle {
        http_addr,
        bind_host_is_localhost,
        socket_path,
        token,
        token_file,
        library_name,
        state,
        threads,
        _registry_guard: registry_guard,
    })
}

pub fn run_serve(cfg: DaemonConfig) -> i32 {
    run_serve_with_origins(cfg, &[], false)
}

pub fn run_serve_with_compact(cfg: DaemonConfig, compact_json: bool) -> i32 {
    run_serve_with_origins(cfg, &[], compact_json)
}

pub fn run_serve_with_origins(
    cfg: DaemonConfig,
    allow_origins: &[String],
    compact_json: bool,
) -> i32 {
    let format = if compact_json {
        OutputFormat::Jsonl
    } else {
        OutputFormat::Json
    };
    run_serve_with_options(
        cfg,
        &ServeRunOptions {
            allow_origins: allow_origins.to_vec(),
            format,
            open_browser: false,
        },
    )
}

pub fn run_serve_with_options(cfg: DaemonConfig, opts: &ServeRunOptions) -> i32 {
    let handle = match start_daemon_with_origins(cfg, &opts.allow_origins) {
        Ok(h) => h,
        Err(err) => {
            eprintln!("{}", crate::render::render_error(&err, opts.format));
            return err.code.exit_category().exit_code();
        }
    };
    let output = format_serve_startup_output(&handle, &opts.allow_origins, opts.format);
    let _ = crate::write_stdout_line(&output);
    if opts.open_browser {
        let inspector_url = format!("{}/", handle.display_url());
        launch_browser_best_effort(&inspector_url);
    }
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
                let _ = stream.set_nonblocking(false);
                if let Some(permit) = state.try_acquire_connection() {
                    let fallback = stream.try_clone().ok();
                    let conn_state = Arc::clone(&state);
                    if thread::Builder::new()
                        .spawn(move || {
                            let _permit = permit;
                            handle_http_connection(stream, conn_state);
                        })
                        .is_err()
                    {
                        if let Some(mut fb) = fallback {
                            let _ = fb.set_write_timeout(Some(Duration::from_millis(200)));
                            write_http_503(
                                &mut fb,
                                "daemon worker thread limit reached; retry later",
                            );
                        }
                    }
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
                let _ = stream.set_nonblocking(false);
                if let Some(permit) = state.try_acquire_connection() {
                    let fallback = stream.try_clone().ok();
                    let conn_state = Arc::clone(&state);
                    if thread::Builder::new()
                        .spawn(move || {
                            let _permit = permit;
                            handle_unix_connection(stream, conn_state);
                        })
                        .is_err()
                    {
                        if let Some(mut fb) = fallback {
                            let _ = fb.set_write_timeout(Some(Duration::from_millis(200)));
                            write_unix_retryable_overload(
                                &mut fb,
                                "daemon worker thread limit reached; retry later",
                            );
                        }
                    }
                } else {
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
                    write_unix_retryable_overload(
                        &mut stream,
                        "daemon connection limit reached; retry later",
                    );
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
}
