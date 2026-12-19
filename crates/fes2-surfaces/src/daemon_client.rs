#[cfg(unix)]
use fes2_model::{ErrorCode, RpcEnvelope};
use fes2_model::{FesError, Outcome, Principal, Request};
#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
static CLI_NO_DAEMON: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_cli_no_daemon(disabled: bool) {
    #[cfg(unix)]
    CLI_NO_DAEMON.store(disabled, Ordering::Relaxed);
    #[cfg(not(unix))]
    let _ = disabled;
}

#[cfg(not(unix))]
pub fn try_execute_via_daemon(
    _cwd: &Path,
    _principal: &Principal,
    _request: &Request,
) -> Option<Result<Outcome, FesError>> {
    None
}

#[cfg(unix)]
pub fn try_execute_via_daemon(
    cwd: &Path,
    principal: &Principal,
    request: &Request,
) -> Option<Result<Outcome, FesError>> {
    if CLI_NO_DAEMON.load(Ordering::Relaxed)
        || std::env::var_os("FES2_NO_DAEMON").is_some_and(|v| v == "1" || v == "true")
    {
        return None;
    }
    if matches!(
        request,
        Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::CacheGc(_)
    ) {
        return None;
    }
    if let Some(explicit_sock) = std::env::var_os("FES2_DAEMON_SOCKET")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        return match execute_over_unix_socket(&explicit_sock, cwd, principal, request) {
            Ok(Some(outcome)) => Some(Ok(outcome)),
            Ok(None) => None,
            Err(err) => Some(Err(err)),
        };
    }

    let discovered_sock = crate::daemon_registry::discover_matching_socket(cwd)?;
    match execute_over_unix_socket(&discovered_sock, cwd, principal, request) {
        Ok(Some(outcome)) => Some(Ok(outcome)),
        Ok(None) => None,
        Err(err) if err.code == ErrorCode::IoError => None,
        Err(err) => Some(Err(err)),
    }
}

#[cfg(unix)]
fn execute_over_unix_socket(
    sock_path: &Path,
    cwd: &Path,
    principal: &Principal,
    request: &Request,
) -> Result<Option<Outcome>, FesError> {
    let stream = UnixStream::connect(sock_path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed connecting to FES2_DAEMON_SOCKET '{}': {e}",
                sock_path.display()
            ),
        )
        .with_suggestion(
            "Ensure `fes serve --socket ...` is running, unset `FES2_DAEMON_SOCKET`, or pass `FES2_NO_DAEMON=1`.",
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    write_wire_request(&stream, sock_path, cwd, principal, request)?;
    read_wire_response(stream, sock_path)
}

#[cfg(unix)]
fn write_wire_request(
    stream: &UnixStream,
    sock_path: &Path,
    cwd: &Path,
    principal: &Principal,
    request: &Request,
) -> Result<(), FesError> {
    let library_override = std::env::var("FES2_LIBRARY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let wire = crate::daemon::RpcWireRequest {
        cwd: cwd.to_path_buf(),
        principal: Some(principal.clone()),
        library_override,
        request: request.clone(),
    };
    let line = serde_json::to_string(&wire).map_err(|e| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("failed encoding daemon request: {e}"),
        )
    })?;
    let mut writer = stream.try_clone().map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "failed cloning daemon socket stream '{}': {e}",
                sock_path.display()
            ),
        )
    })?;
    writeln!(writer, "{line}")
        .and_then(|()| writer.flush())
        .map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed writing request to FES2_DAEMON_SOCKET '{}': {e}",
                    sock_path.display()
                ),
            )
        })
}

#[cfg(unix)]
fn read_wire_response(stream: UnixStream, sock_path: &Path) -> Result<Option<Outcome>, FesError> {
    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    if let Err(e) = reader.read_line(&mut resp_line) {
        return Err(FesError::new(
            ErrorCode::IoError,
            format!(
                "failed reading response from FES2_DAEMON_SOCKET '{}': {e}",
                sock_path.display()
            ),
        ));
    }
    if resp_line.trim().is_empty() {
        return Err(FesError::new(
            ErrorCode::IoError,
            format!(
                "FES2_DAEMON_SOCKET '{}' closed connection without a response",
                sock_path.display()
            ),
        ));
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp_line) {
        if val
            .get("library_mismatch")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return Ok(None);
        }
    }
    let env = RpcEnvelope::from_json_str(&resp_line).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!(
                "invalid response from FES2_DAEMON_SOCKET '{}': {}",
                sock_path.display(),
                err.message
            ),
        )
    })?;
    if env.ok {
        let outcome = env.result.ok_or_else(|| {
            FesError::new(
                ErrorCode::IoError,
                "daemon response ok=true is missing result payload",
            )
        })?;
        Ok(Some(outcome))
    } else {
        let err = env.error.unwrap_or_else(|| {
            FesError::new(
                ErrorCode::IoError,
                "daemon response ok=false is missing error payload",
            )
        });
        Err(err)
    }
}
