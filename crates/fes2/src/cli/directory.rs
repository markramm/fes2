//! The check on `-C <dir>`, made before anything looks for a library or a daemon.
//!
//! Library discovery walks up from the directory it is given and then tries the user's default
//! library, so a mistyped directory would otherwise read, or write, a KB the caller did not name.

use crate::cli::args::Commands;
use fes2_model::{ErrorCode, FesError};
use std::io::ErrorKind;
use std::path::Path;

/// Refuses a `-C` path that is not confirmed to be a directory, whatever the reason.
///
/// A directory that is itself locked passes: it exists, and discovery reports it as unreadable.
pub(crate) fn require_directory(dir: &Path, cmd: &Commands) -> Result<(), FesError> {
    let problem = match std::fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => "is not a directory".to_owned(),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if creates_directory(cmd) {
                return Ok(());
            }
            "does not exist".to_owned()
        }
        Err(err) => format!("cannot be inspected: {err}"),
    };
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!("`-C` directory '{}' {problem}", dir.display()),
    )
    .with_suggestion(
        "Check the path and that you may open every folder above it; a relative one starts at the current directory. To create a KB, run `fes init <dir>`.",
    ))
}

/// `init <dir>` and `demo --dir <dir>` create their target, which may be below a `-C` directory that
/// is not there yet. `demo` alone uses a scratch directory and ignores `-C`.
fn creates_directory(cmd: &Commands) -> bool {
    matches!(cmd, Commands::Init { .. } | Commands::Demo { .. })
}
