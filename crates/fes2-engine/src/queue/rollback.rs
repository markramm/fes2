//! Undoes the frontmatter half of a durable claim or release whose `.kb/meta/` record could not
//! be written.
//!
//! The write lock keeps other `fes` processes out of the file, but not an editor. The original
//! bytes go back only while the file still holds what `fes` wrote.

use crate::files::atomic::atomic_write_bytes;
use fes2_model::FesError;
use fes2_patch::compute_blake3_hex;
use std::path::Path;

/// A frontmatter patch that is on disk while its `.kb/meta/` record is not.
pub(crate) struct UnrecordedPatch<'a> {
    pub rel_path: &'a str,
    pub abs_path: &'a Path,
    pub orig_bytes: &'a [u8],
    /// `content_hash` of the bytes that `fes` wrote.
    pub written_hash: &'a str,
    /// What the patch did, such as `claim by 'worker-1'`.
    pub action: &'a str,
}

impl UnrecordedPatch<'_> {
    /// Restores the original bytes and returns `cause`. When they cannot be restored, the returned
    /// error also names the file and what is left in it.
    pub(crate) fn undo(&self, mut cause: FesError) -> FesError {
        let left_because = match std::fs::read(self.abs_path) {
            Ok(now) if compute_blake3_hex(&now) == self.written_hash => {
                match atomic_write_bytes(self.abs_path, self.orig_bytes) {
                    Ok(()) => return cause,
                    Err(err) => format!("it could not be restored: {}", err.message),
                }
            }
            Ok(_) => "something else changed the file in the meantime".to_owned(),
            Err(err) => format!("it could not be read: {err}"),
        };
        cause.message = format!(
            "{}. The {} is still in '{}' without its record, because {left_because}. \
             Check the state and assignee in that file.",
            cause.message.trim_end_matches('.'),
            self.action,
            self.rel_path,
        );
        cause
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::UnrecordedPatch;
    use fes2_model::{ErrorCode, FesError};
    use fes2_patch::compute_blake3_hex;

    const ORIG: &str = "---\nid: t\nstatus: open\n---\nBody.\n";
    const CLAIMED: &str = "---\nid: t\nstatus: in_progress\nassignee: w1\n---\nBody.\n";

    /// Undoes the claim with `now` in the file (`None`: no file), returning the message and what
    /// the file holds afterwards.
    fn undo_with(now: Option<&str>) -> (String, Option<String>) {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("t.md");
        if let Some(text) = now {
            std::fs::write(&path, text).unwrap();
        }
        let err = UnrecordedPatch {
            rel_path: "tasks/t.md",
            abs_path: &path,
            orig_bytes: ORIG.as_bytes(),
            written_hash: &compute_blake3_hex(CLAIMED.as_bytes()),
            action: "claim by 'w1'",
        }
        .undo(FesError::new(ErrorCode::IoError, "disk full"));
        assert_eq!(err.code, ErrorCode::IoError);
        (err.message, std::fs::read_to_string(&path).ok())
    }

    #[test]
    fn restores_the_original_when_nothing_else_wrote() {
        let (message, text) = undo_with(Some(CLAIMED));
        assert_eq!(text.as_deref(), Some(ORIG));
        assert_eq!(message, "disk full");
    }

    #[test]
    fn keeps_an_edit_made_after_the_claim_and_says_so() {
        let edited = CLAIMED.replace("Body.", "Body, with a sentence typed meanwhile.");
        let (message, text) = undo_with(Some(&edited));
        assert_eq!(text, Some(edited));
        for part in ["disk full", "claim by 'w1'", "tasks/t.md"] {
            assert!(message.contains(part), "{part}: {message}");
        }
    }

    #[test]
    fn does_not_bring_back_a_file_removed_after_the_claim() {
        let (message, text) = undo_with(None);
        assert_eq!(text, None);
        assert!(message.contains("tasks/t.md"), "{message}");
    }
}
