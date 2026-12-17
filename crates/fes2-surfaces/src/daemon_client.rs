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
use std::time::Duration;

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
    if std::env::var_os("FES2_NO_DAEMON").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    if matches!(
        request,
        Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::CacheGc(_)
    ) {
        return None;
    }
    let sock_path = std::env::var_os("FES2_DAEMON_SOCKET")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)?;

    let stream = UnixStream::connect(&sock_path).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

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
    let line = match serde_json::to_string(&wire) {
        Ok(s) => s,
        Err(e) => {
            return Some(Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("failed encoding daemon request: {e}"),
            )))
        }
    };
    let mut writer = stream.try_clone().ok()?;
    if writeln!(writer, "{line}").is_err() || writer.flush().is_err() {
        return None;
    }
    let mut reader = BufReader::new(stream);
    let mut resp_line = String::new();
    if reader.read_line(&mut resp_line).is_err() || resp_line.trim().is_empty() {
        return None;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&resp_line) {
        if val
            .get("library_mismatch")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        {
            return None;
        }
    }
    let env = match RpcEnvelope::from_json_str(&resp_line) {
        Ok(e) => e,
        Err(err) => return Some(Err(err)),
    };
    if env.ok {
        env.result.map(Ok)
    } else {
        env.error.map(Err)
    }
}
