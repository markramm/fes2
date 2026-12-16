use fes2_model::{ErrorCode, FesError};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
