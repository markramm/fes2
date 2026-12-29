//! Locations on this machine: the user's `config.toml`, the cache directory, and the index
//! database path for a library.
//!
//! Also syncs the index for a library's KBs and maps I/O errors to error codes.

use crate::library::{LibraryContext, UserConfigToml};
use fes2_index::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use fes2_patch::compute_blake3_hex;
use std::cell::RefCell;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static CACHE_PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static SCOPED_CACHE_DIR_OVERRIDE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

pub(crate) fn with_scoped_cache_dir_override<T>(
    override_dir: Option<&Path>,
    f: impl FnOnce() -> T,
) -> T {
    struct ResetGuard(Option<PathBuf>);
    impl Drop for ResetGuard {
        fn drop(&mut self) {
            SCOPED_CACHE_DIR_OVERRIDE.with(|cell| {
                *cell.borrow_mut() = self.0.take();
            });
        }
    }
    let prev = SCOPED_CACHE_DIR_OVERRIDE.with(|cell| {
        std::mem::replace(&mut *cell.borrow_mut(), override_dir.map(Path::to_path_buf))
    });
    let _guard = ResetGuard(prev);
    f()
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub(crate) fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return home_dir().unwrap_or_else(|| PathBuf::from(trimmed));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

/// Resolves a KB path written in `.fes2-library.toml` or `config.toml`:
/// expands `~`, preserves absolute paths, and anchors relative paths to `base_dir` (never `$PWD`).
pub(crate) fn resolve_config_kb_path(base_dir: Option<&Path>, raw: &str) -> PathBuf {
    let expanded = expand_tilde(raw);
    if expanded.is_absolute() {
        return expanded;
    }
    match base_dir {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(expanded),
        _ => expanded,
    }
}

pub(crate) fn default_user_config_path() -> Option<PathBuf> {
    if let Some(xdg) = env_non_empty("XDG_CONFIG_HOME") {
        return Some(expand_tilde(&xdg).join("fes2").join("config.toml"));
    }
    home_dir().map(|h| h.join(".config").join("fes2").join("config.toml"))
}

pub(crate) fn resolve_user_config_path() -> Option<(PathBuf, bool)> {
    if let Some(raw) = env_non_empty("FES2_CONFIG") {
        return Some((expand_tilde(&raw), true));
    }
    default_user_config_path().map(|p| (p, false))
}

pub(crate) fn active_config_path_hint() -> String {
    resolve_user_config_path().map_or_else(
        || "~/.config/fes2/config.toml".to_owned(),
        |(p, _)| p.display().to_string(),
    )
}

pub(crate) fn load_user_config() -> Result<UserConfigToml, FesError> {
    let mut cfg = match resolve_user_config_path() {
        Some((path, is_explicit_env)) => {
            if path.is_dir() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "config path '{}'{} is a directory, expected a TOML file",
                        path.display(),
                        if is_explicit_env {
                            " (from FES2_CONFIG)"
                        } else {
                            ""
                        }
                    ),
                )
                .with_suggestion(format!(
                    "Point FES2_CONFIG to a TOML file path (e.g. '{}/config.toml').",
                    path.display()
                )));
            }
            if !path.is_file() {
                if is_explicit_env {
                    return Err(FesError::new(
                        ErrorCode::KbNotFound,
                        format!(
                            "config file '{}' (from FES2_CONFIG) does not exist",
                            path.display()
                        ),
                    )
                    .with_suggestion(format!(
                        "Create '{}' (e.g. via `fes kb add <name> <path>`) or unset FES2_CONFIG.",
                        path.display()
                    )));
                }
                UserConfigToml::default()
            } else {
                let raw = std::fs::read_to_string(&path).map_err(|err| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!("failed reading '{}': {err}", path.display()),
                    )
                })?;
                let mut parsed = toml::from_str::<UserConfigToml>(&raw).map_err(|err| {
                    FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("invalid config '{}': {err}", path.display()),
                    )
                })?;
                let parent_dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                parsed.config_dir = Some(
                    std::fs::canonicalize(parent_dir).unwrap_or_else(|_| parent_dir.to_path_buf()),
                );
                parsed
            }
        }
        None => UserConfigToml::default(),
    };

    if let Some(extra) = std::env::var_os("FES2_TRUSTED_LIBRARY_FILES") {
        for item in std::env::split_paths(&extra) {
            if !item.as_os_str().is_empty() {
                cfg.trusted_library_files
                    .push(item.to_string_lossy().into_owned());
            }
        }
    }
    Ok(cfg)
}

pub(crate) fn io_kind_to_error_code(kind: ErrorKind) -> ErrorCode {
    if kind == ErrorKind::PermissionDenied {
        ErrorCode::PermissionDenied
    } else if kind == ErrorKind::NotFound {
        ErrorCode::KbNotFound
    } else {
        ErrorCode::IoError
    }
}

pub(crate) fn io_entry_read_error(path: &Path, err: &std::io::Error) -> FesError {
    let code = if err.kind() == ErrorKind::PermissionDenied {
        ErrorCode::PermissionDenied
    } else if err.kind() == ErrorKind::NotFound {
        ErrorCode::NotFound
    } else {
        ErrorCode::IoError
    };
    FesError::new(code, format!("failed reading '{}': {err}", path.display()))
}

pub(crate) fn is_unreadable_error(err: &FesError) -> bool {
    matches!(
        err.code,
        ErrorCode::PermissionDenied | ErrorCode::KbNotFound | ErrorCode::NotFound
    )
}

pub(crate) fn canonical_kb_root_key(root_dir: &Path) -> String {
    if let Some(worktree_key) = crate::lease_scope::git_worktree_lease_key_input(root_dir) {
        return compute_blake3_hex(worktree_key.as_bytes());
    }
    let canonical = std::fs::canonicalize(root_dir).unwrap_or_else(|_| root_dir.to_path_buf());
    compute_blake3_hex(canonical.to_string_lossy().as_bytes())
}

fn cache_dir_error(msg: String) -> FesError {
    FesError::new(ErrorCode::IoError, msg).with_suggestion(
        "Set FES2_CACHE_DIR to a writable shared cache directory so all agents share one lease database.",
    )
}

fn ensure_writable_cache_dir(dir: &Path, source: &str) -> Result<PathBuf, FesError> {
    std::fs::create_dir_all(dir).map_err(|err| {
        cache_dir_error(format!(
            "FeS2 cache directory '{}' (from {source}) is not writable: {err}",
            dir.display()
        ))
    })?;
    if !dir.is_dir() {
        return Err(cache_dir_error(format!(
            "FeS2 cache path '{}' (from {source}) is not a directory",
            dir.display()
        )));
    }
    let pid = std::process::id();
    for _ in 0..8 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = CACHE_PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
        let probe = dir.join(format!(".fes2-write-probe-{pid}-{nanos}-{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&probe) {
            Ok(file) => {
                drop(file);
                let _ = std::fs::remove_file(&probe);
                return Ok(dir.to_path_buf());
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => {
                return Err(cache_dir_error(format!(
                    "FeS2 cache directory '{}' (from {source}) is not writable: {err}",
                    dir.display()
                )));
            }
        }
    }
    Err(cache_dir_error(format!(
        "FeS2 cache directory '{}' (from {source}) is not writable: write probe collided",
        dir.display()
    )))
}

pub(crate) fn env_is_truthy(key: &str) -> bool {
    env_non_empty(key)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

pub(crate) fn resolve_cache_dir_path(
    override_dir: Option<&Path>,
) -> Result<(PathBuf, &'static str), FesError> {
    if let Some(dir) = override_dir {
        return Ok((dir.to_path_buf(), "cache_dir_override"));
    }
    if let Some(scoped) = SCOPED_CACHE_DIR_OVERRIDE.with(|cell| cell.borrow().clone()) {
        return Ok((scoped, "cache_dir_override"));
    }
    if let Some(env_dir) = env_non_empty("FES2_CACHE_DIR") {
        let path = expand_tilde(&env_dir);
        return Ok((path, "FES2_CACHE_DIR"));
    }
    if cfg!(test) || env_is_truthy("FES2_DENY_DEFAULT_CACHE") {
        return Err(cache_dir_error(
            "refusing default FeS2 cache directory (~/.cache/fes2 or $XDG_CACHE_HOME/fes2) \
             while default-cache guard (FES2_DENY_DEFAULT_CACHE / test mode) is active"
                .to_owned(),
        ));
    }
    if let Some(xdg) = env_non_empty("XDG_CACHE_HOME") {
        let candidate = expand_tilde(&xdg).join("fes2");
        return Ok((candidate, "XDG_CACHE_HOME"));
    }
    if let Some(home) = home_dir() {
        let candidate = home.join(".cache").join("fes2");
        return Ok((candidate, "HOME"));
    }
    Err(cache_dir_error(
        "cannot determine FeS2 cache directory: none of FES2_CACHE_DIR, XDG_CACHE_HOME, or HOME is set"
            .to_owned(),
    ))
}

fn resolve_cache_dir(override_dir: Option<&Path>) -> Result<PathBuf, FesError> {
    let (dir, source) = resolve_cache_dir_path(override_dir)?;
    ensure_writable_cache_dir(&dir, source)
}

fn sanitize_cache_name_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "library".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn compute_cache_db_path(
    library_name: &str,
    anchor_path: &Path,
    override_dir: Option<&Path>,
) -> Result<PathBuf, FesError> {
    let hash_full = compute_blake3_hex(anchor_path.to_string_lossy().as_bytes());
    let short_hash = hash_full
        .strip_prefix("blake3:")
        .unwrap_or(&hash_full)
        .chars()
        .take(8)
        .collect::<String>();
    let safe_name = sanitize_cache_name_segment(library_name);
    let db_filename = format!("{safe_name}-{short_hash}.db");
    let cache_dir = resolve_cache_dir(override_dir)?;
    let db_path = cache_dir.join(&db_filename);
    debug_assert_eq!(db_path.parent(), Some(cache_dir.as_path()));
    Ok(db_path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KbSyncCounts {
    pub kb: String,
    pub files_indexed: usize,
    pub files_removed: usize,
    pub changed_ids: Vec<String>,
    pub removed_ids: Vec<String>,
    pub changed_paths: Vec<String>,
    /// The `(first, last)` change-log sequence numbers logged for this KB during the sync, if any.
    pub change_seq_span: Option<(u64, u64)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SyncBatchResult {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub warnings: Vec<String>,
    pub per_kb: Vec<KbSyncCounts>,
}

pub(crate) fn sync_all_kbs(
    ctx: &mut LibraryContext,
    index: &mut SqliteIndex,
) -> Result<SyncBatchResult, FesError> {
    let kb_names = ctx.kb_names();
    sync_specific_kbs(ctx, index, &kb_names)
}

pub(crate) fn sync_specific_kbs(
    ctx: &mut LibraryContext,
    index: &mut SqliteIndex,
    kb_names: &[String],
) -> Result<SyncBatchResult, FesError> {
    let all_kbs: Vec<String> = ctx
        .kb_names()
        .into_iter()
        .chain(ctx.unreadable_kbs().iter().map(|u| u.kb.clone()))
        .collect();
    index.set_known_library_kbs(all_kbs);
    let mut out = SyncBatchResult::default();
    let mut demoted: Vec<(String, FesError)> = Vec::new();
    for name in kb_names {
        let Ok(handle) = ctx.resolve_kb(Some(name)) else {
            continue;
        };
        if let Err(err) = crate::write::delete_journal::reconcile_pending_deletes_unlocked(handle) {
            if is_unreadable_error(&err) {
                demoted.push((name.clone(), err));
                continue;
            }
            return Err(err);
        }
        // Lock order: the write lock before `sync_kb`, as every write takes it (`write/lock.rs`).
        let indexed = index.has_indexed_kb(name);
        let Ok(guard) = crate::files::lock::KbWriteLock::for_sync(handle, indexed) else {
            continue;
        };
        let synced = index.sync_kb(&handle.as_disk_source());
        drop(guard);
        match synced {
            Ok(st) => {
                out.files_indexed += st.files_indexed;
                out.files_removed += st.files_removed;
                if st.files_indexed > 0
                    || st.files_removed > 0
                    || !st.changed_ids.is_empty()
                    || !st.removed_ids.is_empty()
                    || !st.changed_paths.is_empty()
                {
                    out.per_kb.push(KbSyncCounts {
                        kb: name.clone(),
                        files_indexed: st.files_indexed,
                        files_removed: st.files_removed,
                        changed_ids: st.changed_ids,
                        removed_ids: st.removed_ids,
                        changed_paths: st.changed_paths,
                        change_seq_span: st.change_seq_span,
                    });
                }
                out.warnings.extend(st.warnings);
            }
            Err(err) if is_unreadable_error(&err) => {
                demoted.push((name.clone(), err));
            }
            Err(err) => return Err(err),
        }
    }
    for (name, err) in demoted {
        ctx.mark_kb_unreadable(&name, &err);
    }
    if out.files_indexed + out.files_removed >= 250 {
        index.checkpoint_wal();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::compute_cache_db_path;
    use std::path::Path;
    use tempfile::TempDir;

    #[test]
    fn compute_cache_db_path_sanitizes_traversal_and_keeps_leases_in_cache_dir() {
        let tmp = TempDir::new().unwrap();
        let cache_dir = tmp.path().join("cache");
        for malicious in [
            "../../pwn/x",
            "foo/../../../pwn",
            "..\\..\\pwn\\y",
            "..",
            ".",
            "a/b/c",
            "bad\0name",
        ] {
            let db_path =
                compute_cache_db_path(malicious, Path::new("/tmp/anchor"), Some(&cache_dir))
                    .unwrap();
            assert_eq!(
                db_path.parent(),
                Some(cache_dir.as_path()),
                "cache DB escaped cache_dir for '{malicious}': {}",
                db_path.display()
            );
            let leases_path = db_path.parent().unwrap().join("leases.db");
            assert_eq!(leases_path, cache_dir.join("leases.db"));
            let fname = db_path.file_name().unwrap().to_str().unwrap();
            assert!(!fname.contains('/') && !fname.contains('\\') && !fname.contains(".."));
        }
    }
}
