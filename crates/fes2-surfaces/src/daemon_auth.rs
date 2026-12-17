use fes2_model::{ErrorCode, FesError, Principal};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::net::SocketAddr;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(crate) const SESSION_TTL_SECS: u64 = 3600;
const MAX_ACTIVE_SESSIONS: usize = 1024;
pub(crate) const MAX_SESSIONS_PER_ACTOR: usize = 32;

struct SessionRecord {
    principal: Principal,
    expires_at: Instant,
    seq: u64,
}

pub(crate) struct DaemonAuthStore {
    master_token: String,
    issued_tokens: Mutex<Vec<(String, Principal)>>,
    sessions: Mutex<HashMap<String, SessionRecord>>,
    session_seq: AtomicU64,
}

impl DaemonAuthStore {
    pub(crate) fn new(master_token: String) -> Self {
        Self {
            master_token,
            issued_tokens: Mutex::new(Vec::new()),
            sessions: Mutex::new(HashMap::new()),
            session_seq: AtomicU64::new(0),
        }
    }

    pub(crate) fn issue_token(&self, actor: impl Into<String>) -> Result<String, FesError> {
        let token = generate_random_hex_token()?;
        let principal = Principal::token(actor);
        let mut guard = self
            .issued_tokens
            .lock()
            .map_err(|_| FesError::new(ErrorCode::IoError, "daemon auth token lock poisoned"))?;
        guard.push((token.clone(), principal));
        Ok(token)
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
            matched = Some(Principal::token("http-token"));
        }
        matched
    }

    pub(crate) fn mint_session(&self, principal: Principal) -> Result<String, FesError> {
        let sid = generate_random_hex_token()?;
        let now = Instant::now();
        let mut guard = self
            .sessions
            .lock()
            .map_err(|_| FesError::new(ErrorCode::IoError, "daemon session store lock poisoned"))?;
        guard.retain(|_, rec| rec.expires_at > now);

        while guard
            .values()
            .filter(|rec| rec.principal.actor == principal.actor)
            .count()
            >= MAX_SESSIONS_PER_ACTOR
        {
            let Some(oldest_actor_key) = guard
                .iter()
                .filter(|(_, rec)| rec.principal.actor == principal.actor)
                .min_by_key(|(_, rec)| (rec.expires_at, rec.seq))
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            guard.remove(&oldest_actor_key);
        }

        if guard.len() >= MAX_ACTIVE_SESSIONS {
            return Err(FesError::new(
                ErrorCode::IoError,
                "active session capacity reached",
            ));
        }

        let seq = self.session_seq.fetch_add(1, Ordering::Relaxed);
        guard.insert(
            sid.clone(),
            SessionRecord {
                principal,
                expires_at: now + Duration::from_secs(SESSION_TTL_SECS),
                seq,
            },
        );
        Ok(sid)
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

pub(crate) fn parse_http_headers(
    lines: &[String],
) -> Result<BTreeMap<String, String>, (u16, &'static str, String)> {
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for hline in lines {
        let Some((raw_k, raw_v)) = hline.split_once(':') else {
            continue;
        };
        let key = raw_k.trim().to_ascii_lowercase();
        let val = raw_v.trim().to_owned();
        if matches!(key.as_str(), "host" | "origin" | "content-length")
            && headers.contains_key(&key)
        {
            return Err((
                400,
                "Bad Request",
                format!("duplicate '{key}' header rejected"),
            ));
        }
        if key == "cookie" {
            if let Some(existing) = headers.get_mut(&key) {
                if !val.is_empty() {
                    if !existing.is_empty() {
                        existing.push_str("; ");
                    }
                    existing.push_str(&val);
                }
                continue;
            }
        }
        headers.insert(key, val);
    }
    Ok(headers)
}

pub(crate) fn extract_header_token(headers: &BTreeMap<String, String>) -> Option<&str> {
    if let Some(auth) = headers.get("authorization") {
        let trimmed = auth.trim();
        if trimmed.len() > 7
            && trimmed
                .get(..6)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
            && trimmed
                .as_bytes()
                .get(6)
                .is_some_and(|b| *b == b' ' || *b == b'\t')
        {
            let tok = trimmed[7..].trim();
            if !tok.is_empty() {
                return Some(tok);
            }
        }
    }
    headers
        .get("x-fes2-token")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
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
    let mut existed_empty = false;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("refusing symlink at token file '{}'", path.display()),
                ));
            }
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("token file path '{}' is not a regular file", path.display()),
                ));
            }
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
            existed_empty = true;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting token file '{}': {e}", path.display()),
            ));
        }
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    ensure_token_parent_dir(parent)?;
    let token = generate_random_hex_token()?;
    if existed_empty {
        write_token_via_exclusive_temp(parent, path, &token)?;
    } else {
        write_token_exclusive(path, &token)?;
    }
    Ok(token)
}

fn ensure_token_parent_dir(parent: &Path) -> Result<(), FesError> {
    if parent.exists() {
        return Ok(());
    }
    #[cfg(unix)]
    let res = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent);
    #[cfg(not(unix))]
    let res = std::fs::create_dir_all(parent);
    res.map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating token directory: {e}"),
        )
    })
}

fn open_exclusive_token_file(path: &Path) -> Result<std::fs::File, FesError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    opts.mode(0o600);
    opts.open(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed creating token file '{}': {e}", path.display()),
        )
    })
}

fn write_token_exclusive(path: &Path, token: &str) -> Result<(), FesError> {
    let mut file = open_exclusive_token_file(path)?;
    if let Err(e) = writeln!(file, "{token}").and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("failed writing token file '{}': {e}", path.display()),
        ));
    }
    #[cfg(unix)]
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    Ok(())
}

fn write_token_via_exclusive_temp(parent: &Path, dest: &Path, token: &str) -> Result<(), FesError> {
    let suffix = generate_random_hex_token()?;
    let tmp = parent.join(format!(".fes2-tok-{}", &suffix[..16]));
    write_token_exclusive(&tmp, token)?;
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        FesError::new(
            ErrorCode::IoError,
            format!("failed replacing token file '{}': {e}", dest.display()),
        )
    })
}

pub(crate) fn generate_random_hex_token() -> Result<String, FesError> {
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 32];
        let mut f = std::fs::File::open("/dev/urandom").map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed opening OS CSPRNG (/dev/urandom): {e}"),
            )
        })?;
        f.read_exact(&mut bytes).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading OS CSPRNG (/dev/urandom): {e}"),
            )
        })?;
        Ok(hex_encode(&bytes))
    }
    #[cfg(not(unix))]
    {
        Err(FesError::new(
            ErrorCode::IoError,
            "OS CSPRNG unavailable on this platform",
        ))
    }
}

#[cfg(unix)]
pub(crate) fn generate_short_hex_id() -> Result<String, FesError> {
    let full = generate_random_hex_token()?;
    Ok(full.chars().take(6).collect())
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
