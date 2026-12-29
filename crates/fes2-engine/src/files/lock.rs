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

impl KbWriteLock {
    /// The lock a sync that no request asked for takes before indexing the KB. It must not
    /// index while another process holds the write lock: it would see that process's half-done
    /// write and report it as an outside edit. If this cache already holds the KB
    /// (`may_skip`), the sync skips it this round, since the holder syncs it before letting go:
    /// `Err(SkipSync)`. If not, the request needs the KB indexed, so the sync waits for the
    /// lock. `Ok(None)` when the KB has no lock file (no FeS2 write has happened there) or it
    /// cannot be opened: the sync goes ahead without one.
    pub(crate) fn for_sync(handle: &KbHandle, may_skip: bool) -> Result<Option<Self>, SkipSync> {
        let path = handle.root_dir().join(".kb").join(".write.lock");
        let Ok(file) = OpenOptions::new().read(true).open(path) else {
            return Ok(None);
        };
        let locked = if may_skip {
            match file.try_lock_shared() {
                Ok(()) => true,
                Err(std::fs::TryLockError::WouldBlock) => return Err(SkipSync),
                Err(std::fs::TryLockError::Error(_)) => false,
            }
        } else {
            file.lock_shared().is_ok()
        };
        Ok(locked.then_some(Self { file }))
    }
}

/// Another process holds the KB's write lock, and the sync may leave the KB for this round.
pub(crate) struct SkipSync;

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
