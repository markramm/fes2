//! The check on `-C <dir>`, made before anything looks for a library or a daemon.
//!
//! Library discovery walks up from the directory it is given and then tries the user's default
//! library, so a mistyped directory would otherwise read, or write, a KB the caller did not name.

use crate::cli::args::Commands;
use fes2_model::{ErrorCode, FesError};
use std::io::ErrorKind;
use std::path::Path;

/// Refuses a `-C` directory that does not exist or is not a directory.
///
/// A directory that cannot be inspected for lack of permission passes: it may exist, and the KBs
/// in it are then reported as unreadable.
pub(crate) fn require_directory(dir: &Path, cmd: &Commands) -> Result<(), FesError> {
    let problem = match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => "is not a directory",
        Err(err) if err.kind() == ErrorKind::PermissionDenied => return Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if creates_directory(cmd) {
                return Ok(());
            }
            "does not exist"
        }
        Err(_) => "is not a usable directory",
    };
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!("`-C` directory '{}' {problem}", dir.display()),
    )
    .with_suggestion(
        "Check the path; a relative one starts at the current directory. To create a KB there, run `fes init <dir>`.",
    ))
}

/// `init` and `demo` create their target, which may be inside a `-C` directory that is not there yet.
fn creates_directory(cmd: &Commands) -> bool {
    matches!(cmd, Commands::Init { .. } | Commands::Demo { .. })
}
