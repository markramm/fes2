//! Writes a file by writing a temp file and renaming it over the destination, so a reader never
//! sees a half-written file.
//!
//! Temp files have unpredictable names and are created with `O_EXCL`. Inside a KB they go in
//! `.kb/.tmp/`, a directory whose own `.gitignore` hides it from Git.

use fes2_model::{ErrorCode, FesError};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);
const TMP_CREATE_RETRIES: usize = 16;

pub(crate) fn atomic_write_str(dest: &Path, content: &str) -> Result<(), FesError> {
    atomic_write_bytes(dest, content.as_bytes())
}

pub(crate) fn atomic_write_bytes(dest: &Path, content: &[u8]) -> Result<(), FesError> {
    let Some(parent) = dest.parent() else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "invalid file destination",
        ));
    };
    let target_parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        std::fs::create_dir_all(parent).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating directory '{}': {e}", parent.display()),
            )
        })?;
        parent
    };

    let tmp_dir = resolve_atomic_tmp_dir(target_parent)?;
    match write_and_rename(dest, target_parent, &tmp_dir, content) {
        Ok(()) => Ok(()),
        Err((_exdev_err, true)) if tmp_dir != target_parent => {
            // Cross-device rename fallback when `.kb` sits on a separate mount point.
            write_and_rename(dest, target_parent, target_parent, content)
                .map_err(|(fallback_err, _)| fallback_err)
        }
        Err((err, _)) => Err(err),
    }
}

/// Atomically writes `content` to `dest` using a temp file directly in `dest`'s parent directory,
/// without creating any `.kb/.tmp/` side-effect directory. Used by `UndoLog` so rollback unwinds
/// cleanly without untracked internal directories.
pub(crate) fn atomic_write_bytes_direct(dest: &Path, content: &[u8]) -> Result<(), FesError> {
    let Some(parent) = dest.parent() else {
        return Err(FesError::new(
            ErrorCode::IoError,
            "invalid file destination",
        ));
    };
    let target_parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        std::fs::create_dir_all(parent).map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed creating directory '{}': {e}", parent.display()),
            )
        })?;
        parent
    };
    write_and_rename(dest, target_parent, target_parent, content).map_err(|(err, _)| err)
}

fn write_and_rename(
    dest: &Path,
    target_parent: &Path,
    tmp_dir: &Path,
    content: &[u8],
) -> Result<(), (FesError, bool)> {
    #[cfg(unix)]
    let existing_perms = std::fs::symlink_metadata(dest)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions());

    let (tmp_path, mut tmp_file) = create_unique_tmp_file(tmp_dir).map_err(|e| (e, false))?;
    let write_res = tmp_file
        .write_all(content)
        .and_then(|()| tmp_file.sync_all());
    drop(tmp_file);
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err((
            FesError::new(ErrorCode::IoError, format!("failed writing temp file: {e}")),
            false,
        ));
    }

    #[cfg(unix)]
    if let Some(perms) = existing_perms {
        if let Err(e) = std::fs::set_permissions(&tmp_path, perms) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err((
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed preserving permissions on '{}': {e}", dest.display()),
                ),
                false,
            ));
        }
    }

    if let Err(e) = std::fs::rename(&tmp_path, dest) {
        let is_exdev = is_cross_device_error(&e);
        let _ = std::fs::remove_file(&tmp_path);
        return Err((
            FesError::new(
                ErrorCode::IoError,
                format!("failed renaming temp file into '{}': {e}", dest.display()),
            ),
            is_exdev,
        ));
    }

    sync_dir(target_parent).map_err(|e| (e, false))
}

#[cfg(unix)]
fn is_cross_device_error(err: &std::io::Error) -> bool {
    // EXDEV is 18 on Linux, macOS, and BSDs.
    err.kind() == ErrorKind::CrossesDevices || err.raw_os_error() == Some(18)
}

#[cfg(not(unix))]
fn is_cross_device_error(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::CrossesDevices
}

/// Fsyncs a directory so newly renamed, created, or unlinked directory entries survive power loss.
pub(crate) fn sync_dir(dir: &Path) -> Result<(), FesError> {
    #[cfg(unix)]
    {
        let target = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        match File::open(target) {
            Ok(file) => {
                if let Err(err) = file.sync_all() {
                    if !is_dir_fsync_unsupported(&err) {
                        return Err(FesError::new(
                            ErrorCode::IoError,
                            format!("failed syncing directory '{}': {err}", target.display()),
                        ));
                    }
                }
            }
            Err(err) if is_dir_fsync_unsupported(&err) => {}
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "failed opening directory '{}' for sync: {err}",
                        target.display()
                    ),
                ));
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
    }
    Ok(())
}

#[cfg(unix)]
fn is_dir_fsync_unsupported(err: &std::io::Error) -> bool {
    matches!(err.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported)
}

fn find_kb_root_for_dir(start: &Path) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if dir.join("kb.yaml").is_file() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    None
}

/// Ensures `dir` exists as a real (non-symlink) directory and contains a self-ignoring `.gitignore`
/// (`*\n`) so temp/journal artifacts never appear in `git status` or `git add .`.
pub(crate) fn ensure_self_ignored_dir(kb_root: &Path, sub_name: &str) -> Result<PathBuf, FesError> {
    let kb_dir = kb_root.join(".kb");
    ensure_real_dir(&kb_dir)?;
    let target_dir = kb_dir.join(sub_name);
    ensure_real_dir(&target_dir)?;
    let ignore_path = target_dir.join(".gitignore");
    let needs_write = match std::fs::symlink_metadata(&ignore_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "refusing symlinked KB internal ignore file '{}'",
                        ignore_path.display()
                    ),
                ));
            }
            if !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected regular file at '{}'", ignore_path.display()),
                ));
            }
            let existing = std::fs::read(&ignore_path).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading '{}': {err}", ignore_path.display()),
                )
            })?;
            existing != b"*\n"
        }
        Err(err) if err.kind() == ErrorKind::NotFound => true,
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", ignore_path.display()),
            ));
        }
    };
    if needs_write {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        crate::write::paths::apply_nofollow(&mut opts);
        let mut f = opts.open(&ignore_path).map_err(|err| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed writing '{}': {err}", ignore_path.display()),
            )
        })?;
        f.write_all(b"*\n")
            .and_then(|()| f.sync_all())
            .map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed syncing '{}': {err}", ignore_path.display()),
                )
            })?;
        drop(f);
        sync_dir(&target_dir)?;
    }
    Ok(target_dir)
}

fn ensure_real_dir(dir: &Path) -> Result<(), FesError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!(
                        "refusing symlinked KB internal directory '{}'",
                        dir.display()
                    ),
                ));
            }
            if !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("expected directory at '{}'", dir.display()),
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if let Err(create_err) = std::fs::create_dir(dir) {
                if create_err.kind() != ErrorKind::AlreadyExists {
                    return Err(FesError::new(
                        ErrorCode::IoError,
                        format!("failed creating '{}': {create_err}", dir.display()),
                    ));
                }
            }
            let meta = std::fs::symlink_metadata(dir).map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed inspecting '{}': {e}", dir.display()),
                )
            })?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(FesError::new(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing invalid KB internal directory '{}'", dir.display()),
                ));
            }
            Ok(())
        }
        Err(err) => Err(FesError::new(
            ErrorCode::IoError,
            format!("failed inspecting '{}': {err}", dir.display()),
        )),
    }
}

fn resolve_atomic_tmp_dir(target_parent: &Path) -> Result<PathBuf, FesError> {
    let Some(kb_root) = find_kb_root_for_dir(target_parent) else {
        return Ok(target_parent.to_path_buf());
    };
    ensure_self_ignored_dir(&kb_root, ".tmp")
}

fn generate_tmp_suffix() -> String {
    let mut bytes = [0u8; 16];
    let got_urandom = File::open("/dev/urandom")
        .and_then(|mut f| {
            use std::io::Read;
            f.read_exact(&mut bytes)
        })
        .is_ok();
    if !got_urandom {
        let mut hasher = blake3::Hasher::new();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        hasher.update(&nanos.to_le_bytes());
        hasher.update(&std::process::id().to_le_bytes());
        let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
        hasher.update(&seq.to_le_bytes());
        let hash = hasher.finalize();
        bytes.copy_from_slice(&hash.as_bytes()[..16]);
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(32);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn open_exclusive_tmp(tmp_path: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(tmp_path)
}

pub(crate) fn create_unique_tmp_file(tmp_dir: &Path) -> Result<(PathBuf, File), FesError> {
    for _ in 0..TMP_CREATE_RETRIES {
        let suffix = generate_tmp_suffix();
        let tmp_path = tmp_dir.join(format!(".fes2-tmp-{suffix}"));
        match open_exclusive_tmp(&tmp_path) {
            Ok(file) => return Ok((tmp_path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!("failed creating temp file '{}': {e}", tmp_path.display()),
                ));
            }
        }
    }
    Err(FesError::new(
        ErrorCode::IoError,
        format!(
            "failed creating unique temp file in '{}' after {TMP_CREATE_RETRIES} attempts",
            tmp_dir.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::open_exclusive_tmp;
    use super::{atomic_write_bytes, create_unique_tmp_file};
    use fes2_model::ErrorCode;
    use tempfile::TempDir;

    #[test]
    fn atomic_write_uses_unpredictable_o_excl_temp_files() {
        let tmp = TempDir::new().unwrap();
        let (p1, f1) = create_unique_tmp_file(tmp.path()).unwrap();
        let (p2, f2) = create_unique_tmp_file(tmp.path()).unwrap();
        drop((f1, f2));
        assert_ne!(p1, p2);
        let name1 = p1.file_name().unwrap().to_str().unwrap();
        assert!(name1.starts_with(".fes2-tmp-"));
        assert_eq!(name1.len(), ".fes2-tmp-".len() + 32);
        let _ = std::fs::remove_file(&p1);
        let _ = std::fs::remove_file(&p2);

        #[cfg(unix)]
        {
            let victim = tmp.path().join("victim.txt");
            std::fs::write(&victim, "untouched").unwrap();
            let predictable = tmp
                .path()
                .join(format!(".fes2-tmp-{}-0", std::process::id()));
            std::os::unix::fs::symlink(&victim, &predictable).unwrap();

            let dest = tmp.path().join("target.md");
            atomic_write_bytes(&dest, b"safe payload").unwrap();
            assert_eq!(std::fs::read_to_string(&dest).unwrap(), "safe payload");
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched");
        }
    }

    #[test]
    fn atomic_write_cleans_temp_files_on_error_and_refuses_planted_symlinks() {
        let tmp = TempDir::new().unwrap();
        let dir_dest = tmp.path().join("dest-is-dir");
        std::fs::create_dir_all(&dir_dest).unwrap();

        let err = atomic_write_bytes(&dir_dest, b"must-clean-up").unwrap_err();
        assert_eq!(err.code, ErrorCode::IoError);

        let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".fes2-tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        #[cfg(unix)]
        {
            let victim = tmp.path().join("victim-direct.txt");
            std::fs::write(&victim, "original").unwrap();
            let planted_existing = tmp.path().join(".fes2-tmp-planted-existing");
            std::os::unix::fs::symlink(&victim, &planted_existing).unwrap();
            let err_exist = open_exclusive_tmp(&planted_existing).unwrap_err();
            assert_eq!(err_exist.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "original");

            let missing_victim = tmp.path().join("victim-dangling.txt");
            let planted_dangling = tmp.path().join(".fes2-tmp-planted-dangling");
            std::os::unix::fs::symlink(&missing_victim, &planted_dangling).unwrap();
            let err_dangle = open_exclusive_tmp(&planted_dangling).unwrap_err();
            assert_eq!(err_dangle.kind(), std::io::ErrorKind::AlreadyExists);
            assert!(!missing_victim.exists());
        }
    }

    #[test]
    fn atomic_write_repairs_empty_gitignore_and_rejects_symlinked_kb_tmp() {
        let tmp = TempDir::new().unwrap();
        let kb = tmp.path().join("kb");
        let tmp_dir = kb.join(".kb").join(".tmp");
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::fs::write(kb.join("kb.yaml"), "version: 2\nname: repair\ntypes: {}\n").unwrap();
        // Simulate crash leaving a 0-byte .kb/.tmp/.gitignore
        let ignore_path = tmp_dir.join(".gitignore");
        std::fs::write(&ignore_path, b"").unwrap();
        assert_eq!(std::fs::read(&ignore_path).unwrap(), b"");

        let note = kb.join("notes/a.md");
        atomic_write_bytes(&note, b"hello").unwrap();
        assert_eq!(std::fs::read(&ignore_path).unwrap(), b"*\n");
        assert_eq!(std::fs::read(&note).unwrap(), b"hello");

        #[cfg(unix)]
        {
            let outside = tmp.path().join("outside");
            std::fs::create_dir_all(&outside).unwrap();
            let kb2 = tmp.path().join("kb2");
            std::fs::create_dir_all(kb2.join(".kb")).unwrap();
            std::fs::write(kb2.join("kb.yaml"), "version: 2\nname: sym\ntypes: {}\n").unwrap();
            std::os::unix::fs::symlink(&outside, kb2.join(".kb").join(".tmp")).unwrap();
            let err = atomic_write_bytes(&kb2.join("notes/b.md"), b"x").unwrap_err();
            assert_eq!(err.code, ErrorCode::OutsideKbRoot);
        }
    }
}
