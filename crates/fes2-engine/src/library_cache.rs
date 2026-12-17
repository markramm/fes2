use crate::library::{LibraryContext, UserConfigToml};
use fes2_index::SqliteIndex;
use fes2_model::{ErrorCode, FesError};
use fes2_patch::compute_blake3_hex;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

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

pub(crate) fn compute_cache_db_path(
    library_name: &str,
    anchor_path: &Path,
    override_dir: Option<&Path>,
) -> PathBuf {
    let hash_full = compute_blake3_hex(anchor_path.to_string_lossy().as_bytes());
    let short_hash = hash_full
        .strip_prefix("blake3:")
        .unwrap_or(&hash_full)
        .chars()
        .take(8)
        .collect::<String>();
    let db_filename = format!("{library_name}-{short_hash}.db");

    if let Some(dir) = override_dir {
        return dir.join(db_filename);
    }
    if let Ok(env_dir) = std::env::var("FES2_CACHE_DIR") {
        if !env_dir.is_empty() {
            return PathBuf::from(env_dir).join(db_filename);
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            let candidate = PathBuf::from(xdg).join("fes2");
            if std::fs::create_dir_all(&candidate).is_ok() {
                return candidate.join(db_filename);
            }
        }
    }
    if let Some(home) = home_dir() {
        let candidate = home.join(".cache").join("fes2");
        if std::fs::create_dir_all(&candidate).is_ok() {
            return candidate.join(db_filename);
        }
    }
    std::env::temp_dir().join("fes2-cache").join(db_filename)
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SyncBatchResult {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub warnings: Vec<String>,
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
    let mut out = SyncBatchResult::default();
    let mut demoted: Vec<(String, FesError)> = Vec::new();
    for name in kb_names {
        let Ok(handle) = ctx.resolve_kb(Some(name)) else {
            continue;
        };
        match index.sync_kb(&handle.as_disk_source()) {
            Ok(st) => {
                out.files_indexed += st.files_indexed;
                out.files_removed += st.files_removed;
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
