use fes2_model::{ErrorCode, FesError, Principal};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, OpenOptionsExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const SESSION_TTL_SECS: u64 = 3600;
const MAX_ACTIVE_SESSIONS: usize = 1024;

struct SessionRecord {
    principal: Principal,
    expires_at: Instant,
}

pub(crate) struct DaemonAuthStore {
    master_token: String,
    issued_tokens: Mutex<Vec<(String, Principal)>>,
    sessions: Mutex<HashMap<String, SessionRecord>>,
}

impl DaemonAuthStore {
    pub(crate) fn new(master_token: String) -> Self {
        Self {
            master_token,
            issued_tokens: Mutex::new(Vec::new()),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn issue_token(&self, actor: impl Into<String>) -> String {
        let token = generate_random_hex_token();
        let principal = Principal::token(actor);
        if let Ok(mut guard) = self.issued_tokens.lock() {
            guard.push((token.clone(), principal));
        }
        token
    }

    pub(crate) fn verify_bearer(&self, supplied: &str) -> Option<Principal> {
        let mut matched: Option<Principal> = None;
        if let Ok(guard) = self.issued_tokens.lock() {
            for (tok, principal) in guard.iter() {
                if constant_time_eq(supplied.as_bytes(), tok.as_bytes()) && matched.is_none() {
                    matched = Some(principal.clone());
                }
            }
        }
        if constant_time_eq(supplied.as_bytes(), self.master_token.as_bytes()) && matched.is_none()
        {
            matched = Some(Principal::token("daemon"));
        }
        matched
    }

    pub(crate) fn mint_session(&self, principal: Principal) -> Option<String> {
        let now = Instant::now();
        let mut guard = self.sessions.lock().ok()?;
        guard.retain(|_, rec| rec.expires_at > now);
        if guard.len() >= MAX_ACTIVE_SESSIONS {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, rec)| rec.expires_at)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        let sid = generate_random_hex_token();
        guard.insert(
            sid.clone(),
            SessionRecord {
                principal,
                expires_at: now + Duration::from_secs(SESSION_TTL_SECS),
            },
        );
        Some(sid)
    }

    pub(crate) fn verify_session(&self, sid: &str) -> Option<Principal> {
        let now = Instant::now();
        let mut guard = self.sessions.lock().ok()?;
        guard.retain(|_, rec| rec.expires_at > now);
        let mut matched: Option<Principal> = None;
        for (stored_sid, rec) in guard.iter() {
            if constant_time_eq(sid.as_bytes(), stored_sid.as_bytes()) && matched.is_none() {
                matched = Some(rec.principal.clone());
            }
        }
        matched
    }
}

pub(crate) fn is_loopback_authority(raw: &str) -> bool {
    let trimmed = raw.trim().to_ascii_lowercase();
    if matches!(trimmed.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
        return true;
    }
    for prefix in ["localhost:", "127.0.0.1:", "[::1]:"] {
        if let Some(port) = trimmed.strip_prefix(prefix) {
            return !port.is_empty() && port.parse::<u16>().is_ok();
        }
    }
    false
}

pub(crate) fn is_allowed_origin(
    raw: &str,
    bound_addr: SocketAddr,
    extra_allowed: &[String],
) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let expected = format!("http://{bound_addr}");
    if trimmed.eq_ignore_ascii_case(&expected) {
        return true;
    }
    if bound_addr.port() == 80 {
        let default_port_origin = match bound_addr.ip() {
            std::net::IpAddr::V4(v4) => format!("http://{v4}"),
            std::net::IpAddr::V6(v6) => format!("http://[{v6}]"),
        };
        if trimmed.eq_ignore_ascii_case(&default_port_origin) {
            return true;
        }
    }
    extra_allowed
        .iter()
        .any(|allowed| allowed.trim().eq_ignore_ascii_case(trimmed))
}

pub(crate) fn is_json_content_type(headers: &BTreeMap<String, String>) -> bool {
    let Some(raw) = headers.get("content-type") else {
        return false;
    };
    let media_type = raw.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/json")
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

pub(crate) fn default_token_path() -> PathBuf {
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

pub(crate) fn load_or_create_token(path: &Path) -> Result<String, FesError> {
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

pub(crate) fn generate_random_hex_token() -> String {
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

#[cfg(unix)]
pub(crate) fn generate_short_hex_id() -> String {
    let full = generate_random_hex_token();
    full.chars().take(6).collect()
}

#[cfg(unix)]
pub(crate) fn bind_unix_socket(
    socket: Option<PathBuf>,
) -> Result<(Option<UnixListener>, Option<PathBuf>), FesError> {
    let Some(sock_path) = socket else {
        return Ok((None, None));
    };
    let parent = sock_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_socket_parent_dir(parent)?;
    validate_existing_socket_path(&sock_path)?;

    let stage_dir = create_private_socket_stage_dir(parent)?;
    let staged_sock = stage_dir.join("s");
    let ul = match UnixListener::bind(&staged_sock) {
        Ok(listener) => listener,
        Err(e) => {
            let _ = std::fs::remove_dir(&stage_dir);
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed binding unix socket '{}': {e}", sock_path.display()),
            ));
        }
    };
    if let Err(err) = harden_and_publish_socket(&staged_sock, &sock_path) {
        drop(ul);
        let _ = std::fs::remove_file(&staged_sock);
        let _ = std::fs::remove_dir(&stage_dir);
        return Err(err);
    }
    let _ = std::fs::remove_dir(&stage_dir);
    ul.set_nonblocking(true)
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("unix nonblocking failed: {e}")))?;
    Ok((Some(ul), Some(sock_path)))
}

#[cfg(unix)]
fn ensure_socket_parent_dir(parent: &Path) -> Result<(), FesError> {
    if parent.exists() {
        return Ok(());
    }
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating socket parent dir: {e}"),
            )
        })
}

#[cfg(unix)]
fn validate_existing_socket_path(sock_path: &Path) -> Result<(), FesError> {
    let meta = match std::fs::symlink_metadata(sock_path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed inspecting socket path '{}': {e}",
                    sock_path.display()
                ),
            ));
        }
    };
    if meta.file_type().is_symlink() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "refusing symlink at daemon socket '{}'",
                sock_path.display()
            ),
        ));
    }
    if !meta.file_type().is_socket() {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!(
                "socket path '{}' exists and is not a unix socket",
                sock_path.display()
            ),
        ));
    }
    if UnixStream::connect(sock_path).is_ok() {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!("daemon socket '{}' is already active", sock_path.display()),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_socket_stage_dir(parent: &Path) -> Result<PathBuf, FesError> {
    for _ in 0..16 {
        let candidate = parent.join(format!(".s{}", generate_short_hex_id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&candidate) {
            Ok(()) => {
                let mode = std::fs::symlink_metadata(&candidate)
                    .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?
                    .permissions()
                    .mode()
                    & 0o777;
                if mode != 0o700 {
                    let _ = std::fs::remove_dir(&candidate);
                    return Err(FesError::new(
                        ErrorCode::IoError,
                        "failed enforcing 0700 mode on private socket staging directory",
                    ));
                }
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating private socket staging directory: {e}"),
                ));
            }
        }
    }
    Err(FesError::new(
        ErrorCode::IoError,
        "failed creating unique private socket staging directory after retries",
    ))
}

#[cfg(unix)]
fn harden_and_publish_socket(staged_sock: &Path, sock_path: &Path) -> Result<(), FesError> {
    std::fs::set_permissions(staged_sock, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed setting 0600 permissions on staged socket: {e}"),
        )
    })?;
    let staged_mode = std::fs::symlink_metadata(staged_sock)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?
        .permissions()
        .mode()
        & 0o777;
    if staged_mode != 0o600 {
        return Err(FesError::new(
            ErrorCode::IoError,
            "staged unix socket does not have expected 0600 permissions",
        ));
    }
    std::fs::rename(staged_sock, sock_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed publishing unix socket '{}': {e}",
                sock_path.display()
            ),
        )
    })?;
    let final_mode = std::fs::symlink_metadata(sock_path)
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?
        .permissions()
        .mode()
        & 0o777;
    if final_mode != 0o600 {
        return Err(FesError::new(
            ErrorCode::IoError,
            "published unix socket does not have expected 0600 permissions",
        ));
    }
    Ok(())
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
