//! Reading and saving the user's `config.toml`.

use crate::library::resolve_user_config_path;
use crate::undo_log::{read_regular_file_nofollow, UndoLog};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) fn require_config_path() -> Result<PathBuf, FesError> {
    resolve_user_config_path().map(|(p, _)| p).ok_or_else(|| {
        FesError::new(
            ErrorCode::IoError,
            "cannot resolve config path: set FES2_CONFIG, XDG_CONFIG_HOME, or HOME",
        )
        .with_suggestion(
            "Set FES2_CONFIG=/path/to/config.toml or ensure XDG_CONFIG_HOME / HOME is set.",
        )
    })
}

pub(crate) fn require_config_path_in(cwd: &Path) -> Result<PathBuf, FesError> {
    let p = require_config_path()?;
    Ok(if p.is_absolute() { p } else { cwd.join(p) })
}

pub(crate) fn read_host_config_utf8_nofollow(
    config_path: &Path,
) -> Result<Option<String>, FesError> {
    match std::fs::symlink_metadata(config_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "refusing symlink or non-regular host config path '{}'",
                        config_path.display()
                    ),
                ));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::IoError,
                format!("failed inspecting '{}': {err}", config_path.display()),
            ));
        }
    }
    let bytes = read_regular_file_nofollow(config_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", config_path.display()),
        )
    })?;
    String::from_utf8(bytes).map(Some).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "refusing lossy rewrite of non-UTF-8 config '{}': {err}",
                config_path.display()
            ),
        )
    })
}

pub(crate) fn read_config_table(config_path: &Path) -> Result<toml::Table, FesError> {
    let raw = std::fs::read_to_string(config_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", config_path.display()),
        )
    })?;
    toml::from_str::<toml::Table>(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid config '{}': {err}", config_path.display()),
        )
    })
}

pub(crate) fn collect_registered_kb_pairs(root: &toml::Table) -> BTreeSet<(String, String)> {
    let mut pairs = BTreeSet::new();
    let Some(libs) = root.get("libraries").and_then(toml::Value::as_table) else {
        return pairs;
    };
    for (lib_name, lib_val) in libs {
        let Some(kb_tbl) = lib_val.as_table() else {
            continue;
        };
        for (kb_name, kb_val) in kb_tbl {
            if extract_kb_path_str(kb_val).is_some() {
                pairs.insert((lib_name.clone(), kb_name.clone()));
            }
        }
    }
    pairs
}

/// Saves `new_root` to `config_path` via `undo`, refusing any save that would silently drop
/// previously registered KBs not explicitly listed in `allowed_removals`.
pub fn save_user_config(
    config_path: &Path,
    new_root: &toml::Table,
    allowed_removals: &[(String, String)],
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    save_user_config_inner(config_path, new_root, allowed_removals, false, undo)
}

pub(crate) fn save_user_config_inner(
    config_path: &Path,
    new_root: &toml::Table,
    allowed_removals: &[(String, String)],
    allow_corrupt_replace: bool,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    if let Some(raw) = read_host_config_utf8_nofollow(config_path)? {
        let existing_tbl = match toml::from_str::<toml::Table>(&raw) {
            Ok(tbl) => Some(tbl),
            Err(err) if allow_corrupt_replace => {
                let _ = err;
                None
            }
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "refusing lossy rewrite of unparseable config '{}': {err}",
                        config_path.display()
                    ),
                )
                .with_suggestion(
                    "Fix the TOML syntax manually or pass --force to replace the unparseable config file.",
                ));
            }
        };
        if let Some(prev) = existing_tbl {
            let prev_pairs = collect_registered_kb_pairs(&prev);
            let next_pairs = collect_registered_kb_pairs(new_root);
            let allowed: BTreeSet<(String, String)> = allowed_removals.iter().cloned().collect();
            let dropped: Vec<String> = prev_pairs
                .difference(&next_pairs)
                .filter(|pair| !allowed.contains(*pair))
                .map(|(lib, kb)| format!("{lib}:{kb}"))
                .collect();
            if !dropped.is_empty() {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "refusing to save '{}': operation would silently drop registered KB(s): {}",
                        config_path.display(),
                        dropped.join(", ")
                    ),
                )
                .with_suggestion(
                    "Use `fes kb remove <kb> --library <lib>` for explicit removals, or preserve existing [libraries] entries before saving.",
                ));
            }
        }
    }

    let rendered = toml::to_string_pretty(new_root).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed serializing config TOML: {err}"),
        )
    })?;
    undo.write_file_atomic(config_path, rendered.as_bytes())
}

pub(crate) fn extract_kb_path_str(val: &toml::Value) -> Option<&str> {
    match val {
        toml::Value::String(s) => Some(s.as_str()),
        toml::Value::Table(t) => t.get("path").and_then(toml::Value::as_str),
        toml::Value::Integer(_)
        | toml::Value::Float(_)
        | toml::Value::Boolean(_)
        | toml::Value::Datetime(_)
        | toml::Value::Array(_) => None,
    }
}

pub(crate) fn extract_string_array(root: &toml::Table, key: &str) -> Vec<String> {
    root.get(key)
        .and_then(toml::Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
