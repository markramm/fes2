//! Reads a Proviso JSON payload from a file, or from stdin when the path is `-`. Shared by the
//! `fes meta` and `fes artifact` commands that ingest one.

use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::io::Read;
use std::path::Path;

pub(crate) fn parse_proviso_json(path: &Path) -> Result<Value, FesError> {
    let raw = read_payload(path)?;
    serde_json::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid Proviso JSON payload: {err}"),
        )
    })
}

fn read_payload(path: &Path) -> Result<String, FesError> {
    if path == Path::new("-") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading Proviso payload from stdin: {e}"),
            )
        })?;
        return Ok(buf);
    }
    std::fs::read_to_string(path).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading Proviso file '{}': {e}", path.display()),
        )
    })
}
