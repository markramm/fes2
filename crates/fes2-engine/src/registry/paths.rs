//! Checking KB names and resolving the directories a registry command is given.

use crate::library::{expand_tilde, find_ancestor_file};
use fes2_model::{ErrorCode, FesError, KbSchema};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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
            if !crate::library::schemaless::dir_contains_kb_markdown_files(&canon) {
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
                    crate::library::schemaless::derive_kb_name_from_dir(&canon)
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
