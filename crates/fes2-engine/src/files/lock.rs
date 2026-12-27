//! The per-KB write lock and the lock on the user's registry file.

use crate::library::KbHandle;
use fes2_model::{ErrorCode, FesError};
use std::fs::{File, OpenOptions};
use std::path::Path;

pub(crate) struct KbWriteLock {
    file: File,
}

impl KbWriteLock {
    pub(crate) fn acquire(handle: &KbHandle) -> Result<Self, FesError> {
        let kb_meta_dir = handle.root_dir().join(".kb");
        std::fs::create_dir_all(&kb_meta_dir).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating '{}': {e}", kb_meta_dir.display()),
            )
        })?;
        let lock_path = kb_meta_dir.join(".write.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed opening lockfile '{}': {e}", lock_path.display()),
                )
            })?;
        file.lock().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring KB write lock: {e}"),
            )
        })?;
        let kb_tmp_dir = kb_meta_dir.join(".tmp");
        if kb_tmp_dir.is_dir() {
            crate::write::paths::cleanup_stale_tmp_files_in_dir(&kb_tmp_dir);
        }
        Ok(Self { file })
    }
}

impl Drop for KbWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) struct ConfigWriteLock {
    file: File,
}

impl ConfigWriteLock {
    pub(crate) fn acquire(config_path: &Path) -> Result<Self, FesError> {
        let parent = config_path.parent().unwrap_or_else(|| Path::new("."));
        let lock_dir = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            std::fs::create_dir_all(parent).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating '{}': {e}", parent.display()),
                )
            })?;
            parent
        };
        let fname = config_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.toml");
        let lock_path = lock_dir.join(format!("{fname}.lock"));
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed opening lockfile '{}': {e}", lock_path.display()),
                )
            })?;
        file.lock().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring config write lock: {e}"),
            )
        })?;
        Ok(Self { file })
    }
}

impl Drop for ConfigWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}
