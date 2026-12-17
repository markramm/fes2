use crate::library::{LibraryContext, UserConfigToml};
use fes2_index::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use fes2_patch::compute_blake3_hex;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static CACHE_PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn lexically_clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            Component::Normal(_) | Component::RootDir | Component::Prefix(_) => out.push(comp),
        }
    }
    out
}

pub(crate) fn trust_violation_error(
    canonical_toml: &Path,
    resolved: &Path,
    kb_name: &str,
) -> FesError {
    let cfg_hint = resolve_user_config_path().map_or_else(
        || "~/.config/fes2/config.toml".to_owned(),
        |(p, _)| p.display().to_string(),
    );
    FesError::new(
        ErrorCode::LibraryTrustViolation,
        format!(
            ".fes2-library.toml at '{}' references outside path '{}' for KB '{kb_name}'",
            canonical_toml.display(),
            resolved.display()
        ),
    )
    .with_suggestion(format!(
        "Run `fes library trust '{}'` (or add it to trusted_library_files in {cfg_hint} / set FES2_TRUSTED_LIBRARY_FILES), or run from inside '{}'.",
        canonical_toml.display(),
        resolved.display()
    ))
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

pub(crate) fn resolve_user_config_path() -> Option<(PathBuf, bool)> {
    if let Some(raw) = env_non_empty("FES2_CONFIG") {
        return Some((expand_tilde(&raw), true));
    }
    home_dir().map(|h| (h.join(".config").join("fes2").join("config.toml"), false))
}

pub(crate) fn load_user_config() -> Result<UserConfigToml, FesError> {
    let mut cfg = match resolve_user_config_path() {
        Some((path, is_explicit_env)) => {
            if !path.is_file() {
                if is_explicit_env {
                    return Err(FesError::new(
                        ErrorCode::KbNotFound,
                        format!(
                            "config file '{}' (from FES2_CONFIG) does not exist",
                            path.display()
                        ),
                    ));
                }
                UserConfigToml::default()
            } else {
                let raw = std::fs::read_to_string(&path).map_err(|err| {
                    FesError::new(
                        ErrorCode::IoError,
                        format!("failed reading '{}': {err}", path.display()),
                    )
                })?;
                toml::from_str::<UserConfigToml>(&raw).map_err(|err| {
                    FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("invalid config '{}': {err}", path.display()),
                    )
                })?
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

fn resolve_cache_dir(override_dir: Option<&Path>) -> Result<PathBuf, FesError> {
    if let Some(dir) = override_dir {
        return ensure_writable_cache_dir(dir, "cache_dir_override");
    }
    if let Some(env_dir) = env_non_empty("FES2_CACHE_DIR") {
        let path = expand_tilde(&env_dir);
        return ensure_writable_cache_dir(&path, "FES2_CACHE_DIR");
    }
    if let Some(xdg) = env_non_empty("XDG_CACHE_HOME") {
        let candidate = expand_tilde(&xdg).join("fes2");
        return ensure_writable_cache_dir(&candidate, "XDG_CACHE_HOME");
    }
    if let Some(home) = home_dir() {
        let candidate = home.join(".cache").join("fes2");
        return ensure_writable_cache_dir(&candidate, "HOME");
    }
    Err(cache_dir_error(
        "cannot determine FeS2 cache directory: none of FES2_CACHE_DIR, XDG_CACHE_HOME, or HOME is set"
            .to_owned(),
    ))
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
    let db_filename = format!("{library_name}-{short_hash}.db");
    let cache_dir = resolve_cache_dir(override_dir)?;
    Ok(cache_dir.join(db_filename))
}

pub fn sync_all_kbs(
    ctx: &mut LibraryContext,
    index: &mut SqliteIndex,
) -> Result<(usize, usize), FesError> {
    let kb_names = ctx.kb_names();
    sync_specific_kbs(ctx, index, &kb_names)
}

pub fn sync_specific_kbs(
    ctx: &mut LibraryContext,
    index: &mut SqliteIndex,
    kb_names: &[String],
) -> Result<(usize, usize), FesError> {
    let mut indexed = 0usize;
    let mut removed = 0usize;
    let mut demoted: Vec<(String, FesError)> = Vec::new();
    for name in kb_names {
        let Ok(handle) = ctx.resolve_kb(Some(name)) else {
            continue;
        };
        match index.sync_kb(&handle.as_disk_source()) {
            Ok(st) => {
                indexed += st.files_indexed;
                removed += st.files_removed;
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
    if indexed + removed >= 250 {
        index.checkpoint_wal();
    }
    Ok((indexed, removed))
}
