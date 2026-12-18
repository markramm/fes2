use crate::library::{expand_tilde, find_ancestor_file, resolve_user_config_path};
use crate::undo_log::{blake3_hex, read_regular_file_nofollow, UndoLog};
use fes2_model::{ErrorCode, FesError, KbSchema};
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

pub(crate) fn read_or_empty_config_table(config_path: &Path) -> Result<toml::Table, FesError> {
    read_or_empty_config_table_for_write(config_path, false).map(|(tbl, _)| tbl)
}

fn read_host_config_utf8_nofollow(config_path: &Path) -> Result<Option<String>, FesError> {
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

pub(crate) fn read_or_empty_config_table_for_write(
    config_path: &Path,
    force_replace_corrupt: bool,
) -> Result<(toml::Table, Option<String>), FesError> {
    let Some(raw) = read_host_config_utf8_nofollow(config_path)? else {
        return Ok((toml::Table::new(), None));
    };
    match toml::from_str::<toml::Table>(&raw) {
        Ok(table) => Ok((table, None)),
        Err(_err) if force_replace_corrupt => {
            let digest = blake3_hex(raw.as_bytes());
            let summary = format!("unparseable host config ({} bytes, {})", raw.len(), digest);
            Ok((toml::Table::new(), Some(summary)))
        }
        Err(err) => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "refusing lossy rewrite of unparseable config '{}': {err}",
                config_path.display()
            ),
        )
        .with_suggestion(
            "Fix the TOML syntax manually or pass --force to replace the unparseable config file.",
        )),
    }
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

fn collect_registered_kb_pairs(root: &toml::Table) -> BTreeSet<(String, String)> {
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

pub(crate) fn ensure_table_field<'a>(
    parent: &'a mut toml::Table,
    key: &str,
    config_path: &Path,
) -> Result<&'a mut toml::Table, FesError> {
    if !parent.contains_key(key) {
        parent.insert(key.to_owned(), toml::Value::Table(toml::Table::new()));
    }
    parent
        .get_mut(key)
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "'{key}' in '{}' must be a TOML table",
                    config_path.display()
                ),
            )
        })
}

pub(crate) fn upsert_kb_entry(
    lib_tbl: &mut toml::Table,
    name: &str,
    canon_str: &str,
) -> Result<&'static str, FesError> {
    match lib_tbl.get_mut(name) {
        Some(toml::Value::Table(tbl)) => {
            tbl.insert("path".to_owned(), toml::Value::String(canon_str.to_owned()));
            Ok("updated")
        }
        Some(toml::Value::String(existing)) => {
            *existing = canon_str.to_owned();
            Ok("updated")
        }
        Some(_) => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("existing KB entry '{name}' must be a path string or table"),
        )),
        None => {
            lib_tbl.insert(name.to_owned(), toml::Value::String(canon_str.to_owned()));
            Ok("added")
        }
    }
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

pub(crate) fn validate_kb_name(name: &str) -> Result<(), FesError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed != name
        || trimmed.contains(':')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.chars().any(char::is_whitespace)
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid KB name '{name}'"),
        ));
    }
    Ok(())
}

pub(crate) fn resolve_input_path(cwd: &Path, input: &Path) -> PathBuf {
    let raw = input.to_string_lossy();
    let expanded = if raw == "~" || raw.starts_with("~/") {
        expand_tilde(&raw)
    } else {
        input.to_path_buf()
    };
    if expanded.is_absolute() {
        expanded
    } else {
        cwd.join(expanded)
    }
}

pub(crate) fn resolve_and_validate_kb_dir(cwd: &Path, path: &Path) -> Result<PathBuf, FesError> {
    let joined = resolve_input_path(cwd, path);
    let canon = std::fs::canonicalize(&joined).map_err(|err| {
        FesError::new(
            ErrorCode::KbNotFound,
            format!("KB path '{}' does not exist: {err}", joined.display()),
        )
    })?;
    let schema_path = canon.join("kb.yaml");
    match std::fs::read_to_string(&schema_path) {
        Ok(raw) => {
            let _ = KbSchema::parse_yaml(&raw)?;
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !crate::library_schemaless::dir_contains_kb_markdown_files(&canon) {
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "missing '{}' and no Markdown files found in '{}'",
                        schema_path.display(),
                        canon.display()
                    ),
                ));
            }
        }
        Err(err) => {
            return Err(FesError::new(
                ErrorCode::KbNotFound,
                format!("missing or unreadable '{}': {err}", schema_path.display()),
            ));
        }
    }
    Ok(canon)
}

pub(crate) fn resolve_library_toml_target(
    cwd: &Path,
    explicit: Option<&Path>,
) -> Result<PathBuf, FesError> {
    if let Some(p) = explicit {
        let resolved = resolve_input_path(cwd, p);
        if resolved.is_dir() {
            return Ok(resolved.join(".fes2-library.toml"));
        }
        return Ok(resolved);
    }
    let canon_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    find_ancestor_file(&canon_cwd, ".fes2-library.toml").ok_or_else(|| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "no .fes2-library.toml found at or above '{}'",
                canon_cwd.display()
            ),
        )
        .with_suggestion(
            "Pass a path to .fes2-library.toml or run inside a workspace containing one.",
        )
    })
}

pub(crate) fn collect_kb_dirs_recursive(
    root: &Path,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), FesError> {
    let mut visited = BTreeSet::new();
    walk_kb_dirs(root, &mut visited, out)
}

fn walk_kb_dirs(
    dir: &Path,
    visited: &mut BTreeSet<PathBuf>,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), FesError> {
    let Ok(canon) = std::fs::canonicalize(dir) else {
        return Ok(());
    };
    if !visited.insert(canon.clone()) {
        return Ok(());
    }
    let kb_yaml = canon.join("kb.yaml");
    if kb_yaml.is_file() {
        if let Ok(raw) = std::fs::read_to_string(&kb_yaml) {
            if let Ok(schema) = KbSchema::parse_yaml(&raw) {
                let kb_name = if schema.name.is_empty() && schema.is_format1() {
                    crate::library_schemaless::derive_kb_name_from_dir(&canon)
                } else {
                    schema.name
                };
                if validate_kb_name(&kb_name).is_ok() {
                    out.push((kb_name, canon.clone()));
                }
            }
        }
    }
    let Ok(rd) = std::fs::read_dir(&canon) else {
        return Ok(());
    };
    let mut subdirs: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_str()?;
            if s.starts_with('.') || matches!(s, "_templates" | "target" | "node_modules") {
                return None;
            }
            let p = e.path();
            p.is_dir().then_some(p)
        })
        .collect();
    subdirs.sort();
    for sub in subdirs {
        walk_kb_dirs(&sub, visited, out)?;
    }
    Ok(())
}
