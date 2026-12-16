use crate::daemon_http::handle_http_connection;
use fes2_engine::{Engine, EngineSession};
use fes2_model::{ErrorCode, FesError, Outcome, Principal, Request, RpcEnvelope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub struct DaemonConfig {
    pub cwd: PathBuf,
    pub bind: String,
    pub socket: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
    pub sync_interval_ms: u64,
}

#[derive(Clone, Debug)]
pub struct SseEvent {
    pub name: &'static str,
    pub data_json: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct RpcWireRequest {
    pub cwd: PathBuf,
    #[serde(default)]
    pub principal: Option<Principal>,
    pub request: Request,
}

pub(crate) struct DaemonState {
    pub session: Mutex<EngineSession>,
    pub kb_roots: Vec<PathBuf>,
    pub cwd: PathBuf,
    pub token: String,
    subscribers: Mutex<Vec<mpsc::Sender<SseEvent>>>,
    pub shutdown: AtomicBool,
}

impl DaemonState {
    pub(crate) fn subscribe(&self) -> mpsc::Receiver<SseEvent> {
        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(tx);
        }
        rx
    }

    pub(crate) fn broadcast(&self, name: &'static str, payload: Value) {
        let data_json = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_owned());
        let evt = SseEvent { name, data_json };
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.retain(|tx| tx.send(evt.clone()).is_ok());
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
            session.sync_for_request(&request)?;
            session.execute_as(principal, request)?
        };
        if let Some((evt_name, payload)) = event_for_request(&req_snapshot, &outcome) {
            self.broadcast(evt_name, payload);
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

    pub fn token_file(&self) -> &Path {
        &self.token_file
    }

    pub fn library_name(&self) -> &str {
        &self.library_name
    }

    pub fn request_shutdown(&self) {
        self.state.shutdown.store(true, Ordering::Relaxed);
    }

    #[cfg(unix)]
    pub fn open_http_pair_stream(&self) -> Result<UnixStream, FesError> {
        let (client, server) = UnixStream::pair().map_err(|e| {
            FesError::new(ErrorCode::IoError, format!("UnixStream::pair failed: {e}"))
        })?;
        let state = Arc::clone(&self.state);
        thread::spawn(move || crate::daemon_http::handle_unix_http_connection(server, state));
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

pub fn event_for_request(req: &Request, outcome: &Outcome) -> Option<(&'static str, Value)> {
    let payload = || serde_json::to_value(outcome).unwrap_or(Value::Null);
    match req {
        Request::Create(c) if !c.dry_run => Some(("entry.created", payload())),
        Request::Patch(p) if !p.dry_run => Some(("entry.patched", payload())),
        Request::Move(_) => Some(("entry.moved", payload())),
        Request::Delete(d) if !d.dry_run => Some(("entry.deleted", payload())),
        Request::MetaAppend(_) => Some(("meta.appended", payload())),
        Request::MetaResolve(_) => Some(("meta.resolved", payload())),
        Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueTransition(_) => Some(("lease.changed", payload())),
        Request::Orient(o) if o.claim_worker.is_some() => Some(("lease.changed", payload())),
        Request::Commit(c) if !c.dry_run => Some(("commit.created", payload())),
        Request::Init(_)
        | Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Delete(_)
        | Request::MetaList(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::Feedback(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::Sync { .. }
        | Request::Health => None,
    }
}

pub fn start_daemon(cfg: DaemonConfig) -> Result<DaemonHandle, FesError> {
    let session = Engine::new(&cfg.cwd).open_session()?;
    let kb_roots = session.kb_roots();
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
        kb_roots,
        cwd: cfg.cwd,
        token: token.clone(),
        subscribers: Mutex::new(Vec::new()),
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
    let _ = crate::write_stdout_line(&serde_json::to_string_pretty(&info).unwrap_or_default());
    while !handle.state.is_shutting_down() {
        thread::sleep(Duration::from_millis(200));
    }
    handle.shutdown();
    0
}

fn accept_http_loop(listener: TcpListener, state: Arc<DaemonState>) {
    while !state.is_shutting_down() {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let conn_state = Arc::clone(&state);
                thread::spawn(move || handle_http_connection(stream, conn_state));
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                thread::sleep(Duration::from_millis(25));
            }
        }
    }
}

#[cfg(unix)]
fn bind_unix_socket(
    socket: Option<PathBuf>,
) -> Result<(Option<UnixListener>, Option<PathBuf>), FesError> {
    let Some(sock_path) = socket else {
        return Ok((None, None));
    };
    if let Some(parent) = sock_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating socket parent dir: {e}"),
            )
        })?;
    }
    if sock_path.exists() {
        if UnixStream::connect(&sock_path).is_ok() {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!("daemon socket '{}' is already active", sock_path.display()),
            ));
        }
        let _ = std::fs::remove_file(&sock_path);
    }
    let ul = UnixListener::bind(&sock_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed binding unix socket '{}': {e}", sock_path.display()),
        )
    })?;
    let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
    ul.set_nonblocking(true)
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("unix nonblocking failed: {e}")))?;
    Ok((Some(ul), Some(sock_path)))
}

#[cfg(unix)]
fn accept_unix_loop(listener: UnixListener, state: Arc<DaemonState>) {
    while !state.is_shutting_down() {
        match listener.accept() {
            Ok((stream, _)) => {
                let conn_state = Arc::clone(&state);
                thread::spawn(move || handle_unix_connection(stream, conn_state));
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
            if !cwd_belongs_to_library(&wire.cwd, &state.kb_roots) {
                serde_json::to_string(&json!({ "library_mismatch": true }))
                    .unwrap_or_else(|_| "{\"library_mismatch\":true}".to_owned())
            } else {
                let principal = wire.principal.unwrap_or_else(Principal::local_default);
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
    let Ok(ctx) = fes2_engine::discover_library(&cand, None) else {
        return false;
    };
    let discovered: Vec<PathBuf> = ctx
        .handles()
        .map(|h| std::fs::canonicalize(h.root_dir()).unwrap_or_else(|_| h.root_dir().to_path_buf()))
        .collect();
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
                    json!({ "files_indexed": indexed, "files_removed": removed }),
                );
            }
        }
    }
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn default_token_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("FES2_STATE_DIR").filter(|s| !s.is_empty()) {
        return PathBuf::from(dir).join("serve.token");
    }
    if let Some(xdg) = std::env::var_os("XDG_STATE_HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("fes2").join("serve.token");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|s| !s.is_empty()) {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("fes2")
            .join("serve.token");
    }
    std::env::temp_dir().join("fes2-serve.token")
}

fn load_or_create_token(path: &Path) -> Result<String, FesError> {
    if path.exists() {
        let existing = std::fs::read_to_string(path).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading token file '{}': {e}", path.display()),
            )
        })?;
        let trimmed = existing.trim().to_owned();
        if !trimmed.is_empty() {
            if !trimmed.bytes().all(|b| b.is_ascii_graphic() && b != b';') {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "token file '{}' contains invalid non-HTTP-token characters",
                        path.display()
                    ),
                ));
            }
            #[cfg(unix)]
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
            return Ok(trimmed);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating token directory: {e}"),
            )
        })?;
    }
    let token = generate_random_hex_token();
    #[cfg(unix)]
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating token file '{}': {e}", path.display()),
            )
        })?;
    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(path)
        .map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating token file '{}': {e}", path.display()),
            )
        })?;
    writeln!(file, "{token}").map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed writing token file '{}': {e}", path.display()),
        )
    })?;
    #[cfg(unix)]
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(token)
}

fn generate_random_hex_token() -> String {
    let mut bytes = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(&mut bytes).is_ok() {
            return hex_encode(&bytes);
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let pid = u128::from(std::process::id());
    let mixed = nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    format!("{mixed:032x}{:032x}", mixed.rotate_left(41) ^ pid)
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}
