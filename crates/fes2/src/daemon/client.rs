//! The CLI side of the daemon's Unix socket: send a request to a running `fes serve` instead of
//! opening the KB in this process.
//!
//! `try_execute_via_daemon` returns `None` when no daemon applies, and the caller then runs the
//! request locally. A write that was sent but not answered is not run again locally, because the
//! daemon may have applied it.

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

/// Why a daemon round trip produced no usable result. The stage decides whether running the
/// request locally as well is safe.
#[cfg(unix)]
enum DaemonFailure {
    /// Nothing reached the daemon, so it cannot have acted on the request.
    NotSent(FesError),
    /// The request was sent and no valid answer came back. The daemon may still apply it.
    NoAnswer(FesError),
    /// The daemon ran the request and answered with this error.
    Answered(FesError),
}

pub(crate) fn set_cli_no_daemon(disabled: bool) {
    #[cfg(unix)]
    CLI_NO_DAEMON.store(disabled, Ordering::Relaxed);
    #[cfg(not(unix))]
    let _ = disabled;
}

#[cfg(not(unix))]
pub(crate) fn try_execute_via_daemon(
    _cwd: &Path,
    _explicit_cwd: bool,
    _principal: &Principal,
    _request: &Request,
) -> Option<Result<Outcome, FesError>> {
    None
}

#[cfg(unix)]
pub(crate) fn try_execute_via_daemon(
    cwd: &Path,
    explicit_cwd: bool,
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
    let resolved_cwd = if cwd.is_absolute() {
        cwd.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(cwd)
    };
    if let Some(explicit_sock) = std::env::var_os("FES2_DAEMON_SOCKET")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    {
        return match execute_over_unix_socket(
            &explicit_sock,
            &resolved_cwd,
            explicit_cwd,
            principal,
            request,
        ) {
            Ok(Some(outcome)) => Some(Ok(outcome)),
            Ok(None) => None,
            Err(DaemonFailure::NotSent(err) | DaemonFailure::Answered(err)) => Some(Err(err)),
            Err(DaemonFailure::NoAnswer(err)) => Some(Err(unanswered_error(err, request))),
        };
    }

    let discovered_sock = crate::daemon::registry::discover_matching_socket(&resolved_cwd)?;
    let read_only = fes2_engine::is_read_only_request(request);
    match execute_over_unix_socket(
        &discovered_sock,
        &resolved_cwd,
        explicit_cwd,
        principal,
        request,
    ) {
        Ok(Some(outcome)) => Some(Ok(outcome)),
        Ok(None) | Err(DaemonFailure::NotSent(_)) => None,
        // A read can run again locally. A write cannot: the daemon may have applied it, or may
        // still apply it, and a local run would then apply it twice.
        Err(DaemonFailure::NoAnswer(_)) if read_only => None,
        Err(DaemonFailure::NoAnswer(err)) => Some(Err(unanswered_error(err, request))),
        Err(DaemonFailure::Answered(err)) if read_only && err.code == ErrorCode::IoError => None,
        Err(DaemonFailure::Answered(err)) => Some(Err(err)),
    }
}

/// Says that a write sent to a silent daemon may have been applied, so the caller checks before
/// retrying. A read is returned unchanged.
#[cfg(unix)]
fn unanswered_error(err: FesError, request: &Request) -> FesError {
    if fes2_engine::is_read_only_request(request) {
        return err;
    }
    FesError::new(
        ErrorCode::IoError,
        format!(
            "{}; the daemon may have applied this write, or may still apply it, so it was not run again locally",
            err.message
        ),
    )
    .with_retryable(false)
    .with_suggestion(
        "Check whether the change landed before retrying (for example `fes get <id>` or `fes meta list <id>`). Pass `--no-daemon` to run without the daemon.",
    )
}

#[cfg(unix)]
fn execute_over_unix_socket(
    sock_path: &Path,
    cwd: &Path,
    explicit_cwd: bool,
    principal: &Principal,
    request: &Request,
) -> Result<Option<Outcome>, DaemonFailure> {
    let stream = UnixStream::connect(sock_path).map_err(|e| {
        DaemonFailure::NotSent(
            FesError::new(
            ErrorCode::IoError,
            format!(
                "failed connecting to FES2_DAEMON_SOCKET '{}': {e}",
                sock_path.display()
            ),
        )
        .with_suggestion(
            "Ensure `fes serve --socket ...` is running, unset `FES2_DAEMON_SOCKET`, or pass `FES2_NO_DAEMON=1`.",
        ),
        )
    })?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    write_wire_request(&stream, sock_path, cwd, explicit_cwd, principal, request)?;
    read_wire_response(stream, sock_path)
}

#[cfg(unix)]
fn write_wire_request(
    stream: &UnixStream,
    sock_path: &Path,
    cwd: &Path,
    explicit_cwd: bool,
    principal: &Principal,
    request: &Request,
) -> Result<(), DaemonFailure> {
    let library_override = std::env::var("FES2_LIBRARY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let wire = crate::daemon::RpcWireRequest {
        cwd: cwd.to_path_buf(),
        explicit_cwd,
        principal: Some(principal.clone()),
        library_override,
        id: None,
        request: request.clone(),
    };
    // An encoding failure is the caller's request, not the transport: report it as answered so
    // it is shown and not retried locally.
    let line = serde_json::to_string(&wire).map_err(|e| {
        DaemonFailure::Answered(FesError::new(
            ErrorCode::InvalidArgument,
            format!("failed encoding daemon request: {e}"),
        ))
    })?;
    let mut writer = stream.try_clone().map_err(|e| {
        DaemonFailure::NotSent(FesError::new(
            ErrorCode::IoError,
            format!(
                "failed cloning daemon socket stream '{}': {e}",
                sock_path.display()
            ),
        ))
    })?;
    writeln!(writer, "{line}")
        .and_then(|()| writer.flush())
        .map_err(|e| {
            // Part of the line may have arrived, so treat it as sent.
            DaemonFailure::NoAnswer(FesError::new(
                ErrorCode::IoError,
                format!(
                    "failed writing request to FES2_DAEMON_SOCKET '{}': {e}",
                    sock_path.display()
                ),
            ))
        })
}

#[cfg(unix)]
fn read_wire_response(
    stream: UnixStream,
    sock_path: &Path,
) -> Result<Option<Outcome>, DaemonFailure> {
    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    if let Err(e) = reader.read_line(&mut resp_line) {
        return Err(DaemonFailure::NoAnswer(FesError::new(
            ErrorCode::IoError,
            format!(
                "failed reading response from FES2_DAEMON_SOCKET '{}': {e}",
                sock_path.display()
            ),
        )));
    }
    if resp_line.trim().is_empty() {
        return Err(DaemonFailure::NoAnswer(FesError::new(
            ErrorCode::IoError,
            format!(
                "FES2_DAEMON_SOCKET '{}' closed connection without a response",
                sock_path.display()
            ),
        )));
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
        DaemonFailure::NoAnswer(FesError::new(
            ErrorCode::IoError,
            format!(
                "invalid response from FES2_DAEMON_SOCKET '{}': {}",
                sock_path.display(),
                err.message
            ),
        ))
    })?;
    if env.ok {
        let outcome = env.result.ok_or_else(|| {
            DaemonFailure::NoAnswer(FesError::new(
                ErrorCode::IoError,
                "daemon response ok=true is missing result payload",
            ))
        })?;
        Ok(Some(outcome))
    } else {
        let err = env.error.unwrap_or_else(|| {
            FesError::new(
                ErrorCode::IoError,
                "daemon response ok=false is missing error payload",
            )
        });
        Err(DaemonFailure::Answered(err))
    }
}
