//! Reusable guest-in-host-state rollback journal (`UndoLog`) for multi-step compound writes.
//!
//! Records newly created files, newly created directories, and modified pre-existing host files
//! in creation order, and unwinds them in reverse order if the compound operation fails before
//! [`UndoLog::commit`].
//!
//! Safety guarantees:
//! - Never unlinks a created file whose current `blake3` digest differs from what was written.
//! - Never calls `remove_dir_all`: removes created directories with `remove_dir` ONLY while empty.
//! - Never overwrites a modified file whose current `blake3` digest differs from what was written.
//! - Never touches any pre-existing file or ancestor directory that was not recorded.
//! - Reports every resource that could not be safely unwound as a structured [`LeftBehindItem`].

use crate::files::atomic::{atomic_write_bytes_direct, sync_dir};
use crate::write::paths::{apply_nofollow, is_symlink_loop_io_error};
use fes2_model::{ErrorCode, FesError};
use std::fmt;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Computes a prefixed lowercase hex `blake3` digest of `bytes`.
pub fn blake3_hex(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

/// Reads a regular file without following symlinks (`O_NOFOLLOW` on Unix) and rejects non-regular files.
pub fn read_regular_file_nofollow(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow(&mut opts);
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

/// One filesystem resource left behind when [`UndoLog::rollback`] cannot safely unwind it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftBehindItem {
    pub path: PathBuf,
    pub reason: String,
}

impl fmt::Display for LeftBehindItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.path.display(), self.reason)
    }
}

/// One recorded mutation inside an [`UndoLog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoEntry {
    /// A brand-new file created by this compound operation.
    CreatedFile {
        path: PathBuf,
        written_blake3: String,
    },
    /// A brand-new directory created by this compound operation (never a pre-existing ancestor).
    CreatedDir { path: PathBuf },
    /// A pre-existing host/config file overwritten by this compound operation.
    ModifiedFile {
        path: PathBuf,
        prior_bytes: Vec<u8>,
        written_blake3: String,
    },
}

/// Reverse-order rollback log for compound filesystem operations.
///
/// Automatically rolls back on [`Drop`] unless [`UndoLog::commit`] or [`UndoLog::rollback`]
/// has already been called.
#[derive(Debug, Default)]
pub struct UndoLog {
    entries: Vec<UndoEntry>,
    committed: bool,
    rolled_back: bool,
}

impl UndoLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_committed(&self) -> bool {
        self.committed
    }

    /// Records a newly created file using the exact bytes written.
    pub fn record_created_file(&mut self, path: impl Into<PathBuf>, written_bytes: &[u8]) {
        self.entries.push(UndoEntry::CreatedFile {
            path: path.into(),
            written_blake3: blake3_hex(written_bytes),
        });
    }

    /// Records a newly created directory (must NOT be a pre-existing ancestor directory).
    pub fn record_created_dir(&mut self, path: impl Into<PathBuf>) {
        self.entries
            .push(UndoEntry::CreatedDir { path: path.into() });
    }

    /// Records a modification to a pre-existing file using its prior bytes and newly written bytes.
    pub fn record_modified_file(
        &mut self,
        path: impl Into<PathBuf>,
        prior_bytes: Vec<u8>,
        written_bytes: &[u8],
    ) {
        self.entries.push(UndoEntry::ModifiedFile {
            path: path.into(),
            prior_bytes,
            written_blake3: blake3_hex(written_bytes),
        });
    }

    /// Creates `dir` and any missing parent directories, recording ONLY newly created directories
    /// in top-down order so rollback removes them bottom-up while empty.
    pub fn create_dir_all_tracked(&mut self, dir: &Path) -> Result<(), FesError> {
        if dir.as_os_str().is_empty() {
            return Ok(());
        }
        let mut missing = Vec::new();
        let mut cur = Some(dir);
        while let Some(path) = cur {
            if path.as_os_str().is_empty() {
                break;
            }
            match std::fs::symlink_metadata(path) {
                Ok(meta) => {
                    if path == dir && !meta.file_type().is_dir() {
                        return Err(FesError::new(
                            ErrorCode::IoError,
                            format!(
                                "expected directory at '{}', found non-directory",
                                dir.display()
                            ),
                        ));
                    }
                    break;
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    missing.push(path.to_path_buf());
                    cur = path.parent();
                }
                Err(err) => {
                    return Err(FesError::new(
                        ErrorCode::IoError,
                        format!("failed inspecting '{}': {err}", path.display()),
                    ));
                }
            }
        }
        missing.reverse();
        for to_create in missing {
            match std::fs::create_dir(&to_create) {
                Ok(()) => {
                    self.record_created_dir(to_create);
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if !std::fs::symlink_metadata(&to_create).is_ok_and(|m| m.file_type().is_dir())
                    {
                        return Err(FesError::new(
                            ErrorCode::IoError,
                            format!(
                                "expected directory at '{}', found non-directory or symlink",
                                to_create.display()
                            ),
                        ));
                    }
                }
                Err(err) => {
                    return Err(FesError::new(
                        ErrorCode::IoError,
                        format!("failed creating '{}': {err}", to_create.display()),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Atomically writes `bytes` to `dest`, creating missing parent directories with tracking and
    /// recording either [`UndoEntry::CreatedFile`] or [`UndoEntry::ModifiedFile`].
    pub fn write_file_atomic(&mut self, dest: &Path, bytes: &[u8]) -> Result<(), FesError> {
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            self.create_dir_all_tracked(parent)?;
        }
        let prior_bytes = match std::fs::symlink_metadata(dest) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_file() {
                    return Err(FesError::new(
                        ErrorCode::IoError,
                        format!(
                            "cannot write file '{}': destination exists and is a symlink or non-regular file",
                            dest.display()
                        ),
                    ));
                }
                let raw = read_regular_file_nofollow(dest).map_err(|err| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!("failed reading existing '{}': {err}", dest.display()),
                    )
                })?;
                Some(raw)
            }
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed inspecting '{}': {err}", dest.display()),
                ));
            }
        };

        atomic_write_bytes_direct(dest, bytes)?;
        match prior_bytes {
            Some(prior) => self.record_modified_file(dest, prior, bytes),
            None => self.record_created_file(dest, bytes),
        }
        Ok(())
    }

    /// Copies `src` to `dst` atomically with full directory and byte-hash tracking.
    pub fn copy_file_tracked(&mut self, src: &Path, dst: &Path) -> Result<(), FesError> {
        let bytes = std::fs::read(src).map_err(|err| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed reading '{}': {err}", src.display()),
            )
        })?;
        self.write_file_atomic(dst, &bytes).map_err(|err| {
            FesError::new(
                err.code,
                format!(
                    "failed copying '{}' to '{}': {}",
                    src.display(),
                    dst.display(),
                    err.message
                ),
            )
        })
    }

    /// Disarms rollback after all steps of the compound operation have succeeded.
    pub fn commit(&mut self) {
        self.committed = true;
        self.entries.clear();
    }

    /// Unwinds all recorded entries in reverse order and returns any items left behind.
    pub fn rollback(&mut self) -> Vec<LeftBehindItem> {
        if self.committed || self.rolled_back {
            return Vec::new();
        }
        self.rolled_back = true;
        let mut left_behind = Vec::new();
        for entry in self.entries.drain(..).rev() {
            if let Some(item) = rollback_entry(entry) {
                left_behind.push(item);
            }
        }
        left_behind
    }

    /// Rolls back all recorded entries and attaches any `left_behind` diagnostics to `err`.
    pub fn attach_rollback_to_error(&mut self, err: FesError) -> FesError {
        let left = self.rollback();
        if left.is_empty() {
            err
        } else {
            let diagnostics = left.into_iter().map(|item| item.to_string()).collect();
            err.with_left_behind(diagnostics)
        }
    }
}

impl Drop for UndoLog {
    fn drop(&mut self) {
        if !self.committed && !self.rolled_back {
            let _ = self.rollback();
        }
    }
}

fn rollback_entry(entry: UndoEntry) -> Option<LeftBehindItem> {
    match entry {
        UndoEntry::CreatedFile {
            path,
            written_blake3,
        } => rollback_created_file(path, &written_blake3),
        UndoEntry::CreatedDir { path } => rollback_created_dir(path),
        UndoEntry::ModifiedFile {
            path,
            prior_bytes,
            written_blake3,
        } => rollback_modified_file(path, &prior_bytes, &written_blake3),
    }
}

fn rollback_created_file(path: PathBuf, written_blake3: &str) -> Option<LeftBehindItem> {
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(LeftBehindItem {
                path,
                reason: format!("failed inspecting created file during rollback: {err}"),
            });
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Some(LeftBehindItem {
            path,
            reason: "path is no longer a regular file; preserved".to_owned(),
        });
    }
    let current = match read_regular_file_nofollow(&path) {
        Ok(b) => b,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) if is_symlink_loop_io_error(&err) || err.kind() == ErrorKind::InvalidInput => {
            return Some(LeftBehindItem {
                path,
                reason: "path is no longer a regular file; preserved".to_owned(),
            });
        }
        Err(err) => {
            return Some(LeftBehindItem {
                path,
                reason: format!("failed reading created file before unlink: {err}"),
            });
        }
    };
    if blake3_hex(&current) != written_blake3 {
        return Some(LeftBehindItem {
            path,
            reason: "file was modified after creation; preserved".to_owned(),
        });
    }
    match std::fs::remove_file(&path) {
        Ok(()) => {
            if let Some(parent) = path.parent() {
                let _ = sync_dir(parent);
            }
            None
        }
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => Some(LeftBehindItem {
            path,
            reason: format!("failed removing created file: {err}"),
        }),
    }
}

fn rollback_created_dir(path: PathBuf) -> Option<LeftBehindItem> {
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => {
            return Some(LeftBehindItem {
                path,
                reason: format!("failed inspecting created directory during rollback: {err}"),
            });
        }
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Some(LeftBehindItem {
            path,
            reason: "path is no longer a directory; preserved".to_owned(),
        });
    }
    match std::fs::remove_dir(&path) {
        Ok(()) => None,
        Err(err) if err.kind() == ErrorKind::NotFound => None,
        Err(err) => Some(LeftBehindItem {
            path,
            reason: format!("directory not empty or could not be removed: {err}"),
        }),
    }
}

fn rollback_modified_file(
    path: PathBuf,
    prior_bytes: &[u8],
    written_blake3: &str,
) -> Option<LeftBehindItem> {
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Some(LeftBehindItem {
                path,
                reason: "modified file was removed externally; prior contents not restored"
                    .to_owned(),
            });
        }
        Err(err) => {
            return Some(LeftBehindItem {
                path,
                reason: format!("failed inspecting modified file during rollback: {err}"),
            });
        }
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Some(LeftBehindItem {
            path,
            reason: "path is no longer a regular file; preserved".to_owned(),
        });
    }
    let current = match read_regular_file_nofollow(&path) {
        Ok(b) => b,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Some(LeftBehindItem {
                path,
                reason: "modified file was removed externally; prior contents not restored"
                    .to_owned(),
            });
        }
        Err(err) if is_symlink_loop_io_error(&err) || err.kind() == ErrorKind::InvalidInput => {
            return Some(LeftBehindItem {
                path,
                reason: "path is no longer a regular file; preserved".to_owned(),
            });
        }
        Err(err) => {
            return Some(LeftBehindItem {
                path,
                reason: format!("failed reading modified file before restore: {err}"),
            });
        }
    };
    if blake3_hex(&current) != written_blake3 {
        return Some(LeftBehindItem {
            path,
            reason: "file was modified after write; prior contents not restored".to_owned(),
        });
    }
    match atomic_write_bytes_direct(&path, prior_bytes) {
        Ok(()) => None,
        Err(err) => Some(LeftBehindItem {
            path,
            reason: format!("failed restoring prior file contents: {}", err.message),
        }),
    }
}
