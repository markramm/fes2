use crate::daemon_auth::{default_token_path, load_or_create_token, DaemonAuthStore};
pub use crate::daemon_events::{event_for_request, DaemonEvent};
use crate::daemon_http::handle_http_connection;
#[cfg(unix)]
use crate::daemon_limits::write_unix_retryable_overload;
use crate::daemon_limits::{write_http_503, ConnectionPermit, DaemonConcurrency, SsePermit};
pub use crate::daemon_limits::{DEFAULT_MAX_CONCURRENT_CONNECTIONS, DEFAULT_MAX_SSE_SUBSCRIBERS};
#[cfg(unix)]
use crate::daemon_unix::bind_unix_socket;
use crate::daemon_watch::{arm_kb_watcher, run_watch_loop};
use fes2_engine::{
    is_read_only_request, AllowAllAuthorizer, Authorizer, Engine, EngineReadSession, EngineSession,
};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request, RpcEnvelope};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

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
    pub required_kbs: Vec<String>,
    pub data_json: String,
}

impl SseEvent {
    pub(crate) fn matches_kb_filter(&self, expected_kb: &str) -> bool {
        self.kb.as_deref() == Some(expected_kb)
            || self.required_kbs.iter().any(|k| k == expected_kb)
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RpcWireRequest {
    pub cwd: PathBuf,
    #[serde(default)]
    pub principal: Option<Principal>,
    #[serde(default)]
    pub library_override: Option<String>,
    pub request: Request,
}

pub(crate) struct DaemonState {
    pub session: Mutex<EngineSession>,
    pub read_session: EngineReadSession,
    pub authorizer: Arc<dyn Authorizer>,
    pub policy_auth: bool,
    pub library_name: String,
    pub kb_roots: Vec<PathBuf>,
    pub cwd: PathBuf,
    pub http_addr: SocketAddr,
    pub allowed_origins: Mutex<Vec<String>>,
    pub auth: DaemonAuthStore,
    pub concurrency: DaemonConcurrency,
    pub shutdown: AtomicBool,
}

impl DaemonState {
    pub(crate) fn try_acquire_connection(&self) -> Option<ConnectionPermit> {
        self.concurrency.try_acquire_connection()
    }

    pub(crate) fn try_subscribe(
        &self,
        principal: Principal,
        kb_filter: Option<String>,
    ) -> Option<(mpsc::Receiver<SseEvent>, SsePermit)> {
        self.concurrency.try_subscribe(principal, kb_filter)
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
        let outcome = {
            let mut session = self
                .session
                .lock()
                .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session lock poisoned"))?;
            session.sync_for_request(principal, &request)?;
            session.execute_as(principal, request)?
        };
        if let Some(event) = event_for_request(&req_snapshot, &outcome) {
            self.broadcast(event);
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
    pub fn open_http_pair_stream(&self) -> Result<UnixStream, FesError> {
        let (client, mut server) = UnixStream::pair().map_err(|e| {
            FesError::new(ErrorCode::IoError, format!("UnixStream::pair failed: {e}"))
        })?;
        let Some(permit) = self.state.try_acquire_connection() else {
            let _ = server.set_write_timeout(Some(Duration::from_millis(200)));
            write_http_503(&mut server, "daemon connection limit reached; retry later");
            return Ok(client);
        };
        let fallback = server.try_clone().ok();
        let state = Arc::clone(&self.state);
        if thread::Builder::new()
            .spawn(move || {
                let _permit = permit;
                crate::daemon_http::handle_unix_http_connection(server, state);
            })
            .is_err()
        {
            if let Some(mut fb) = fallback {
                let _ = fb.set_write_timeout(Some(Duration::from_millis(200)));
                write_http_503(&mut fb, "daemon worker thread limit reached; retry later");
            }
        }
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
    let read_session = session.open_read_session()?;
    let kb_root_map = session.kb_root_map();
    let mut kb_roots = session.kb_roots();
    kb_roots.sort();
    kb_roots.dedup();
    let armed_watcher = arm_kb_watcher(&kb_root_map);
    let library_name = session.library_name().to_owned();
    let token_file = match cfg.token_file {
        Some(path) => path,
        None => default_token_path()?,
    };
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
        read_session,
        authorizer,
        policy_auth,
        library_name: library_name.clone(),
        kb_roots,
        cwd: cfg.cwd,
        http_addr,
        allowed_origins: Mutex::new(Vec::new()),
        auth: DaemonAuthStore::new(token.clone()),
        concurrency: DaemonConcurrency::new(),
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

    let sync_state = Arc::clone(&state);
    let fallback_ms = cfg.sync_interval_ms;
    threads.push(thread::spawn(move || {
        run_watch_loop(sync_state, armed_watcher, fallback_ms)
    }));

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
            } else if wire
                .library_override
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|req_lib| req_lib != state.library_name)
                || !cwd_belongs_to_library(&wire.cwd, &state.kb_roots)
            {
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

pub(crate) fn build_rpc_ops_discovery() -> serde_json::Value {
    const HINTS_JSON: &str = r#"{
        "orient": { "params": { "kb": "optional", "profile": "optional", "id": "optional", "budget_words": "optional", "claim_worker": "optional", "claim_durable": false, "cold_copy": false, "from_index": false } },
        "query": { "params": { "text": "optional", "mode": "lexical|semantic|hybrid", "rerank": false, "entry_type": "optional", "where_clauses": "optional (WhereClause {target, op, value} | expr)", "sort": "optional", "group_by": "optional", "limit": 25 } },
        "get": { "params": { "id": "required", "kb": "optional", "max_body_lines": "optional", "include_fields": true, "from_index": false } },
        "get_many": { "params": [{ "id": "required", "kb": "optional", "max_body_lines": "optional", "include_fields": true, "from_index": false }] },
        "section": { "params": { "id": "required", "kb": "optional", "heading": "optional", "block": "optional" } },
        "create": { "params": { "title": "required", "entry_type": "note", "kb": "optional", "tags": [], "fields": {}, "body": "", "dry_run": false } },
        "patch": { "params": { "id": "required", "ops": "required[]", "expect_hash": "optional", "reason": "optional", "dry_run": false } },
        "move": { "params": { "id": "required", "new_rel_path": "required", "kb": "optional" } },
        "delete": { "params": { "id": "required", "kb": "optional", "expect_hash": "optional", "dry_run": false, "purge_meta": false } },
        "meta_append": { "params": { "id": "required", "kind": "required", "note": "required", "target": "entry", "supersedes": "optional" } },
        "meta_resolve": { "params": { "id": "required", "challenge_id": "required", "note": "required", "kb": "optional", "author": "optional" } },
        "meta_list": { "params": { "id": "required", "kind": "optional", "kb": "optional" } },
        "neighbors": { "params": { "id": "required", "kb": "optional", "depth": "optional", "direction": "out|in|both", "relations": [], "limit": "optional" } },
        "schema": { "params": { "kb": "optional" } },
        "lint": { "params": { "kb": "optional", "rules": [], "min_severity": "optional", "limit": "optional", "permissive": false, "summary": false } },
        "queue_board": { "params": { "kb": "optional" } },
        "queue_ready": { "params": { "kb": "optional", "limit": 25 } },
        "queue_check_ready": { "params": { "id": "required", "kb": "optional" } },
        "queue_review_queue": { "params": { "kb": "optional", "limit": 25 } },
        "queue_oldest": { "params": { "kb": "optional", "limit": 25 } },
        "queue_retest_due": { "params": { "kb": "optional", "undated": false, "limit": 25 } },
        "queue_asks": { "params": { "kb": "optional", "for": "optional", "kind": "optional", "limit": 25 } },
        "queue_pull_next": { "params": { "kb": "optional", "worker_id": "optional", "run_id": "optional", "ttl_secs": 1800, "durable": false } },
        "queue_claim": { "params": { "id": "required", "worker_id": "required", "ttl_secs": 1800, "durable": false } },
        "queue_heartbeat": { "params": { "id": "required", "worker_id": "required", "ttl_secs": 1800 } },
        "queue_release": { "params": { "id": "required", "worker_id": "optional", "force": false } },
        "queue_submit": { "params": { "id": "required", "worker_id": "optional", "note": "optional", "expect_hash": "optional", "force": false } },
        "queue_review": { "params": { "id": "required", "verdict": "approved|changes_requested", "reviewer": "optional", "reason": "optional", "expect_hash": "optional" } },
        "queue_park": { "params": { "id": "required", "worker_id": "optional", "awaiting": "required", "retest_after": "optional", "expect_hash": "optional", "force": false } },
        "queue_absorb": { "params": { "id": "required", "note": "required", "worker_id": "optional" } },
        "queue_transition": { "params": { "id": "required", "to_status": "required", "worker_id": "optional", "reason": "optional", "release_lease": true, "force": false } },
        "queue_pulse": { "params": { "kb": "optional", "since": "optional", "limit": 25 } },
        "commit": { "params": { "ids": "required[]", "message": "required", "dry_run": false } },
        "artifact_attach": { "params": { "kb": "optional", "archive_root": "optional", "source_hash": "optional", "source_ref": "optional" } },
        "artifact_attach_layer": { "params": { "kb": "optional", "source_hash": "required", "layer_kind": "required", "content": "optional", "archive_root": "optional", "layer_hash": "optional", "supersedes_layer_hash": "optional" } },
        "artifact_ingest_proviso": { "params": { "kb": "optional", "payload": "required", "archive_root": "optional", "supersedes_layer_hash": "optional" } },
        "artifact_verify": { "params": { "kb": "optional" } },
        "artifact_slice": { "params": { "kb": "optional", "hash": "required", "layer_hash": "optional", "locator": "required (line:N|lines:N-M)" } },
        "sync": { "params": { "kb": "optional", "embed": false } },
        "health": { "params": {} }
    }"#;
    let mut hints: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(HINTS_JSON).unwrap_or_default();
    let mut out = serde_json::Map::new();
    for &op in Request::http_rpc_op_names() {
        let desc = hints.remove(op).unwrap_or_else(|| json!({ "params": {} }));
        out.insert(op.to_owned(), desc);
    }
    serde_json::Value::Object(out)
}
