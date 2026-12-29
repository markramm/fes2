//! The daemon's Unix socket: creating it with owner-only (`0600`) permissions, and answering one
//! JSON request line per connection.

use crate::daemon::auth::generate_short_hex_id;
use crate::daemon::{DaemonState, RpcWireRequest};
use fes2_model::{ErrorCode, FesError, Principal, Request, RpcEnvelope};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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
    if let Err(e) = ul.set_nonblocking(true) {
        drop(ul);
        let _ = std::fs::remove_file(&sock_path);
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("unix nonblocking failed: {e}"),
        ));
    }
    Ok((Some(ul), Some(sock_path)))
}

fn ensure_socket_parent_dir(parent: &Path) -> Result<(), FesError> {
    match std::fs::symlink_metadata(parent) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "refusing symlink socket parent directory '{}'",
                        parent.display()
                    ),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "socket parent path '{}' is not a directory",
                        parent.display()
                    ),
                ));
            }
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed inspecting socket parent dir '{}': {e}",
                    parent.display()
                ),
            ));
        }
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
        })?;
    let meta = std::fs::symlink_metadata(parent).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed verifying socket parent dir '{}': {e}",
                parent.display()
            ),
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "socket parent path '{}' is not a real directory",
                parent.display()
            ),
        ));
    }
    Ok(())
}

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

fn create_private_socket_stage_dir(parent: &Path) -> Result<PathBuf, FesError> {
    for _ in 0..16 {
        let candidate = parent.join(format!(".s{}", generate_short_hex_id()?));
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
    let final_mode = match std::fs::symlink_metadata(sock_path) {
        Ok(m) => m.permissions().mode() & 0o777,
        Err(e) => {
            let _ = std::fs::remove_file(sock_path);
            return Err(FesError::new(ErrorCode::IoError, e.to_string()));
        }
    };
    if final_mode != 0o600 {
        let _ = std::fs::remove_file(sock_path);
        return Err(FesError::new(
            ErrorCode::IoError,
            "published unix socket does not have expected 0600 permissions",
        ));
    }
    Ok(())
}

pub(crate) fn handle_unix_connection(stream: UnixStream, state: Arc<DaemonState>) {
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
                Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::CacheGc(_)
            ) {
                let env = RpcEnvelope::failure(FesError::new(
                    ErrorCode::PermissionDenied,
                    "host filesystem operations ('init', 'migrate', 'feedback', 'cache_gc') are disabled over the daemon Unix socket; run locally via CLI",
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
                let hide_mask = crate::render::json::entry_fields_hide_mask(&wire.request);
                let env = match state.execute_and_broadcast(&principal, wire.request) {
                    Ok(out) => RpcEnvelope::success(out),
                    Err(err) => RpcEnvelope::failure(err),
                };
                if let Some(mask) = hide_mask {
                    let env_val = crate::render::json::rpc_envelope_to_json_value_with_mask(
                        &env,
                        Some(&mask),
                    );
                    serde_json::to_string(&env_val).unwrap_or_else(|_| "{}".to_owned())
                } else {
                    serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_owned())
                }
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
