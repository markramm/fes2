//! Contained filesystem read/write helpers for HTTP static asset routes.

use crate::daemon_auth::generate_random_hex_token;
use fes2_model::ErrorCode;
use std::fs::{Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_ASSET_READ_BYTES: u64 = 32 * 1024 * 1024;
static FALLBACK_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub(crate) enum AssetError {
    BadRequest(String),
    Forbidden(ErrorCode, String),
    NotFound(String),
    Conflict(String),
    PayloadTooLarge(String),
    Internal(String),
}

pub(crate) fn read_contained_asset(
    kb_root: &Path,
    segments: &[String],
) -> Result<(Vec<u8>, String), AssetError> {
    let canon_root = std::fs::canonicalize(kb_root)
        .map_err(|e| AssetError::Internal(format!("failed resolving KB root: {e}")))?;
    let mut cur = canon_root.clone();
    for (idx, seg) in segments.iter().enumerate() {
        cur.push(seg);
        let meta = match std::fs::symlink_metadata(&cur) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(AssetError::NotFound("asset not found".to_owned()));
            }
            Err(e) => return Err(AssetError::Internal(format!("asset stat failed: {e}"))),
        };
        if is_symlink_or_reparse(&meta) {
            return Err(AssetError::BadRequest(
                "symlinked asset path rejected".to_owned(),
            ));
        }
        let is_last = idx + 1 == segments.len();
        if !is_last && !meta.is_dir() {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
        if is_last && !meta.is_file() {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
    }
    let canon_target = std::fs::canonicalize(&cur)
        .map_err(|_| AssetError::BadRequest("asset path escapes KB root".to_owned()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(AssetError::BadRequest(
            "asset path resolves outside KB root".to_owned(),
        ));
    }

    let mut opts = OpenOptions::new();
    opts.read(true);
    apply_nofollow_read(&mut opts);
    let file = match opts.open(&canon_target) {
        Ok(f) => f,
        Err(e) if is_symlink_loop_io_error(&e) => {
            return Err(AssetError::BadRequest(
                "symlinked asset path rejected".to_owned(),
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(AssetError::NotFound("asset not found".to_owned()));
        }
        Err(e) => return Err(AssetError::Internal(format!("failed opening asset: {e}"))),
    };
    let meta = file
        .metadata()
        .map_err(|e| AssetError::Internal(format!("failed reading asset metadata: {e}")))?;
    if !meta.is_file() || is_symlink_or_reparse(&meta) {
        return Err(AssetError::NotFound("asset not found".to_owned()));
    }
    if meta.len() > MAX_ASSET_READ_BYTES {
        return Err(AssetError::PayloadTooLarge(
            "asset exceeds maximum readable size (32 MiB)".to_owned(),
        ));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_ASSET_READ_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| AssetError::Internal(format!("failed reading asset bytes: {e}")))?;
    if bytes.len() as u64 > MAX_ASSET_READ_BYTES {
        return Err(AssetError::PayloadTooLarge(
            "asset exceeds maximum readable size (32 MiB)".to_owned(),
        ));
    }
    let leaf = segments.last().cloned().unwrap_or_default();
    Ok((bytes, leaf))
}

pub(crate) fn write_contained_asset(
    kb_root: &Path,
    segments: &[String],
    body: &[u8],
    allow_overwrite: bool,
) -> Result<(), AssetError> {
    let canon_root = std::fs::canonicalize(kb_root)
        .map_err(|e| AssetError::Internal(format!("failed resolving KB root: {e}")))?;
    let Some((leaf, parent_segs)) = segments.split_last() else {
        return Err(AssetError::BadRequest(
            "asset relative path must not be empty".to_owned(),
        ));
    };
    let parent_dir = ensure_contained_parent_dirs(&canon_root, parent_segs)?;
    let target_path = parent_dir.join(leaf);
    check_existing_asset_target(&target_path, allow_overwrite)?;

    let rand_suffix = unique_asset_tmp_suffix();
    // Place asset temp files in `<kb_root>/.kb/.tmp/` (with self-ignoring `.gitignore`)
    // so crashed uploads never leave untracked files in `git status`, while staying on the
    // same filesystem for atomic link/rename.
    let tmp_dir = resolve_asset_tmp_dir(&canon_root)?;
    let tmp_path = tmp_dir.join(format!(".fes2-asset-tmp-{rand_suffix}"));
    write_temp_asset_file(&tmp_path, body)?;

    // Re-verify parent containment immediately before link/rename.
    if !parent_still_contained(&canon_root, &parent_dir) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(AssetError::BadRequest(
            "asset parent escaped KB root during upload".to_owned(),
        ));
    }

    if !allow_overwrite {
        let link_res = std::fs::hard_link(&tmp_path, &target_path);
        let _ = std::fs::remove_file(&tmp_path);
        return match link_res {
            Ok(()) => sync_asset_dir(&parent_dir),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(AssetError::Conflict(
                "asset already exists and overwrite=false".to_owned(),
            )),
            Err(e) => Err(AssetError::Internal(format!(
                "failed finalizing asset: {e}"
            ))),
        };
    }

    if let Err(err) = check_existing_asset_target(&target_path, true) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    std::fs::rename(&tmp_path, &target_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp_path);
        AssetError::Internal(format!("failed committing uploaded asset: {e}"))
    })?;
    sync_asset_dir(&parent_dir)
}

fn log_asset_fs_issue(rel_label: &str, host_path: &Path, detail: &str) {
    let safe_path =
        crate::render_sanitize::sanitize_terminal_inline(&host_path.display().to_string());
    let safe_detail = crate::render_sanitize::sanitize_terminal_inline(detail);
    eprintln!("warning: asset storage error for '{rel_label}' ('{safe_path}'): {safe_detail}");
}

fn ensure_real_asset_internal_dir(dir: &Path, rel_label: &'static str) -> Result<(), AssetError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                log_asset_fs_issue(rel_label, dir, "refusing symlinked KB internal directory");
                return Err(AssetError::Forbidden(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked KB internal directory '{rel_label}'"),
                ));
            }
            if !meta.is_dir() {
                log_asset_fs_issue(rel_label, dir, "expected directory");
                return Err(AssetError::Internal(format!(
                    "expected KB internal directory at '{rel_label}'"
                )));
            }
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if let Err(ce) = std::fs::create_dir(dir) {
                if ce.kind() != ErrorKind::AlreadyExists {
                    log_asset_fs_issue(rel_label, dir, &format!("create_dir failed: {ce}"));
                    return Err(AssetError::Internal(format!(
                        "failed creating KB internal directory '{rel_label}'"
                    )));
                }
            }
            let meta = std::fs::symlink_metadata(dir).map_err(|se| {
                log_asset_fs_issue(rel_label, dir, &format!("symlink_metadata failed: {se}"));
                AssetError::Internal(format!(
                    "failed verifying KB internal directory '{rel_label}'"
                ))
            })?;
            if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                log_asset_fs_issue(rel_label, dir, "refusing invalid KB internal directory");
                return Err(AssetError::Forbidden(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing invalid KB internal directory '{rel_label}'"),
                ));
            }
            Ok(())
        }
        Err(e) => {
            log_asset_fs_issue(rel_label, dir, &format!("inspect failed: {e}"));
            Err(AssetError::Internal(format!(
                "failed inspecting KB internal directory '{rel_label}'"
            )))
        }
    }
}

fn resolve_asset_tmp_dir(canon_root: &Path) -> Result<PathBuf, AssetError> {
    const IGNORE_REL: &str = ".kb/.tmp/.gitignore";
    let kb_dir = canon_root.join(".kb");
    ensure_real_asset_internal_dir(&kb_dir, ".kb")?;
    let tmp_dir = kb_dir.join(".tmp");
    ensure_real_asset_internal_dir(&tmp_dir, ".kb/.tmp")?;
    let ignore_path = tmp_dir.join(".gitignore");
    let needs_write = match std::fs::symlink_metadata(&ignore_path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                log_asset_fs_issue(IGNORE_REL, &ignore_path, "refusing symlinked ignore file");
                return Err(AssetError::Forbidden(
                    ErrorCode::OutsideKbRoot,
                    format!("refusing symlinked KB internal ignore file '{IGNORE_REL}'"),
                ));
            }
            if !meta.is_file() {
                log_asset_fs_issue(IGNORE_REL, &ignore_path, "expected regular file");
                return Err(AssetError::Internal(format!(
                    "expected regular file at '{IGNORE_REL}'"
                )));
            }
            let existing = std::fs::read(&ignore_path).map_err(|e| {
                log_asset_fs_issue(IGNORE_REL, &ignore_path, &format!("read failed: {e}"));
                AssetError::Internal(format!("failed reading '{IGNORE_REL}'"))
            })?;
            existing != b"*\n"
        }
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        Err(e) => {
            log_asset_fs_issue(IGNORE_REL, &ignore_path, &format!("inspect failed: {e}"));
            return Err(AssetError::Internal(format!(
                "failed inspecting '{IGNORE_REL}'"
            )));
        }
    };
    if needs_write {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        apply_nofollow_write(&mut opts);
        let mut f = opts.open(&ignore_path).map_err(|e| {
            log_asset_fs_issue(IGNORE_REL, &ignore_path, &format!("open failed: {e}"));
            AssetError::Internal(format!("failed writing '{IGNORE_REL}'"))
        })?;
        f.write_all(b"*\n")
            .and_then(|()| f.sync_all())
            .map_err(|e| {
                log_asset_fs_issue(IGNORE_REL, &ignore_path, &format!("sync failed: {e}"));
                AssetError::Internal(format!("failed syncing '{IGNORE_REL}'"))
            })?;
        drop(f);
        sync_asset_dir(&tmp_dir)?;
    }
    Ok(tmp_dir)
}

fn sync_asset_dir(dir: &Path) -> Result<(), AssetError> {
    #[cfg(unix)]
    if let Ok(file) = std::fs::File::open(dir) {
        if let Err(err) = file.sync_all() {
            if !matches!(err.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported) {
                return Err(AssetError::Internal(format!(
                    "failed syncing asset directory: {err}"
                )));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn unique_asset_tmp_suffix() -> String {
    if let Ok(hex) = generate_random_hex_token() {
        if hex.len() >= 16 {
            return hex[..16].to_owned();
        }
    }
    let pid = std::process::id();
    let seq = FALLBACK_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{pid:x}-{nanos:x}-{seq:x}")
}

fn parent_still_contained(canon_root: &Path, parent_dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(parent_dir) else {
        return false;
    };
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return false;
    }
    std::fs::canonicalize(parent_dir).is_ok_and(|c| c.starts_with(canon_root))
}

fn ensure_contained_parent_dirs(
    canon_root: &Path,
    parent_segs: &[String],
) -> Result<PathBuf, AssetError> {
    let mut cur = canon_root.to_path_buf();
    for seg in parent_segs {
        cur.push(seg);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if is_symlink_or_reparse(&meta) {
                    return Err(AssetError::BadRequest(
                        "symlinked parent directory rejected".to_owned(),
                    ));
                }
                if !meta.is_dir() {
                    return Err(AssetError::BadRequest(
                        "parent path component is not a directory".to_owned(),
                    ));
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if let Err(ce) = std::fs::create_dir(&cur) {
                    if ce.kind() != ErrorKind::AlreadyExists {
                        return Err(AssetError::Internal(format!(
                            "failed creating asset directory: {ce}"
                        )));
                    }
                }
                let meta = std::fs::symlink_metadata(&cur).map_err(|se| {
                    AssetError::Internal(format!("failed verifying asset directory: {se}"))
                })?;
                if is_symlink_or_reparse(&meta) || !meta.is_dir() {
                    return Err(AssetError::BadRequest(
                        "symlinked or invalid asset parent directory rejected".to_owned(),
                    ));
                }
            }
            Err(e) => {
                return Err(AssetError::Internal(format!(
                    "failed inspecting asset parent directory: {e}"
                )));
            }
        }
        let canon_cur = std::fs::canonicalize(&cur)
            .map_err(|_| AssetError::BadRequest("asset parent escapes KB root".to_owned()))?;
        if !canon_cur.starts_with(canon_root) {
            return Err(AssetError::BadRequest(
                "asset parent resolves outside KB root".to_owned(),
            ));
        }
    }
    Ok(cur)
}

fn check_existing_asset_target(
    target_path: &Path,
    allow_overwrite: bool,
) -> Result<(), AssetError> {
    match std::fs::symlink_metadata(target_path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) {
                return Err(AssetError::BadRequest(
                    "refusing to write through symlinked asset path".to_owned(),
                ));
            }
            if !meta.is_file() {
                return Err(AssetError::BadRequest(
                    "target asset path exists and is not a regular file".to_owned(),
                ));
            }
            if !allow_overwrite {
                return Err(AssetError::Conflict(
                    "asset already exists and overwrite=false".to_owned(),
                ));
            }
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AssetError::Internal(format!(
            "failed inspecting asset target path: {e}"
        ))),
    }
}

fn write_temp_asset_file(tmp_path: &Path, body: &[u8]) -> Result<(), AssetError> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    apply_nofollow_write(&mut opts);
    let mut file = opts
        .open(tmp_path)
        .map_err(|e| AssetError::Internal(format!("failed creating temp asset file: {e}")))?;
    if let Err(e) = file.write_all(body).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(tmp_path);
        return Err(AssetError::Internal(format!(
            "failed writing temp asset file: {e}"
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

#[cfg(unix)]
fn unix_o_nofollow_flag() -> Option<i32> {
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )) {
        return Some(0x0100);
    }
    if cfg!(all(
        target_os = "linux",
        any(target_arch = "aarch64", target_arch = "arm")
    )) {
        return Some(0x8000);
    }
    if cfg!(all(
        target_os = "linux",
        any(
            target_arch = "x86_64",
            target_arch = "x86",
            target_arch = "riscv64",
            target_arch = "s390x",
            target_arch = "loongarch64"
        )
    )) {
        return Some(0x20000);
    }
    None
}

#[cfg(unix)]
fn apply_nofollow_read(opts: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(flag) = unix_o_nofollow_flag() {
        opts.custom_flags(flag);
    }
}

#[cfg(not(unix))]
fn apply_nofollow_read(_opts: &mut OpenOptions) {}

#[cfg(unix)]
fn apply_nofollow_write(opts: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(flag) = unix_o_nofollow_flag() {
        opts.custom_flags(flag);
    }
}

#[cfg(not(unix))]
fn apply_nofollow_write(_opts: &mut OpenOptions) {}

#[cfg(unix)]
fn is_symlink_loop_io_error(err: &std::io::Error) -> bool {
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )) {
        return err.raw_os_error() == Some(62);
    }
    if cfg!(target_os = "freebsd") {
        return matches!(err.raw_os_error(), Some(62 | 31));
    }
    if cfg!(target_os = "linux") {
        return err.raw_os_error() == Some(40);
    }
    false
}

#[cfg(not(unix))]
fn is_symlink_loop_io_error(_err: &std::io::Error) -> bool {
    false
}
