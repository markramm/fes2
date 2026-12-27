//! Comment-, whitespace-, and inline-table-preserving TOML editing helpers for user `config.toml`.

use crate::library::resolve_config_kb_path;
use crate::registry::config_file::{collect_registered_kb_pairs, read_host_config_utf8_nofollow};
use crate::undo_log::{blake3_hex, UndoLog};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, Formatted, InlineTable, Item, Table, TableLike, Value};

pub(crate) fn read_or_empty_config_doc(config_path: &Path) -> Result<DocumentMut, FesError> {
    read_or_empty_config_doc_for_write(config_path, false).map(|(doc, _)| doc)
}

pub(crate) fn read_or_empty_config_doc_for_write(
    config_path: &Path,
    force_replace_corrupt: bool,
) -> Result<(DocumentMut, Option<String>), FesError> {
    let Some(raw) = read_host_config_utf8_nofollow(config_path)? else {
        return Ok((DocumentMut::new(), None));
    };
    match raw.parse::<DocumentMut>() {
        Ok(doc) => Ok((doc, None)),
        Err(_err) if force_replace_corrupt => {
            let digest = blake3_hex(raw.as_bytes());
            let summary = format!("unparseable host config ({} bytes, {})", raw.len(), digest);
            Ok((DocumentMut::new(), Some(summary)))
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

pub(crate) fn read_config_doc(config_path: &Path) -> Result<DocumentMut, FesError> {
    let Some(raw) = read_host_config_utf8_nofollow(config_path)? else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("config file '{}' does not exist", config_path.display()),
        ));
    };
    raw.parse::<DocumentMut>().map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid config '{}': {err}", config_path.display()),
        )
    })
}

/// Saves a `toml_edit::DocumentMut` via `undo`, preserving comments/formatting while enforcing
/// symlink refusal, unparseable host config protection, and silent-KB-drop refusal.
pub(crate) fn save_user_config_doc(
    config_path: &Path,
    new_doc: &DocumentMut,
    allowed_removals: &[(String, String)],
    allow_corrupt_replace: bool,
    undo: &mut UndoLog,
) -> Result<(), FesError> {
    let rendered = new_doc.to_string();
    let next_tbl = toml::from_str::<toml::Table>(&rendered).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed validating edited config TOML: {err}"),
        )
    })?;
    if let Some(raw) = read_host_config_utf8_nofollow(config_path)? {
        let existing_tbl = match toml::from_str::<toml::Table>(&raw) {
            Ok(tbl) => Some(tbl),
            Err(_) if allow_corrupt_replace => None,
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
            let next_pairs = collect_registered_kb_pairs(&next_tbl);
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
    undo.write_file_atomic(config_path, rendered.as_bytes())
}

pub(crate) fn ensure_doc_library_table<'a>(
    doc: &'a mut DocumentMut,
    target_lib: &str,
    config_path: &Path,
) -> Result<&'a mut dyn TableLike, FesError> {
    let root = doc.as_table_mut();
    if !root.contains_key("libraries") {
        let mut tbl = Table::new();
        tbl.set_implicit(true);
        root.insert("libraries", Item::Table(tbl));
    }
    let libs_item = root.get_mut("libraries").ok_or_else(|| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "'libraries' in '{}' must be a TOML table",
                config_path.display()
            ),
        )
    })?;
    match libs_item {
        Item::Table(libs_tbl) => {
            if !libs_tbl.contains_key(target_lib) {
                libs_tbl.insert(target_lib, Item::Table(Table::new()));
            }
            libs_tbl
                .get_mut(target_lib)
                .and_then(Item::as_table_like_mut)
                .ok_or_else(|| {
                    FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!(
                            "'{target_lib}' in '{}' must be a TOML table",
                            config_path.display()
                        ),
                    )
                })
        }
        Item::Value(Value::InlineTable(libs_inline)) => {
            if !libs_inline.contains_key(target_lib) {
                libs_inline.insert(target_lib, Value::InlineTable(InlineTable::new()));
            }
            match libs_inline.get_mut(target_lib) {
                Some(Value::InlineTable(lib_inline)) => Ok(lib_inline as &mut dyn TableLike),
                None
                | Some(
                    Value::String(_)
                    | Value::Integer(_)
                    | Value::Float(_)
                    | Value::Boolean(_)
                    | Value::Datetime(_)
                    | Value::Array(_),
                ) => Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "'{target_lib}' in '{}' must be a TOML table",
                        config_path.display()
                    ),
                )),
            }
        }
        Item::None
        | Item::ArrayOfTables(_)
        | Item::Value(
            Value::String(_)
            | Value::Integer(_)
            | Value::Float(_)
            | Value::Boolean(_)
            | Value::Datetime(_)
            | Value::Array(_),
        ) => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "'libraries' in '{}' must be a TOML table",
                config_path.display()
            ),
        )),
    }
}

pub(crate) fn extract_doc_kb_path_str(item: &Item) -> Option<&str> {
    match item {
        Item::Value(Value::String(s)) => Some(s.value().as_str()),
        Item::Value(Value::InlineTable(t)) => t.get("path").and_then(Value::as_str),
        Item::Table(t) => t.get("path").and_then(Item::as_str),
        Item::None
        | Item::ArrayOfTables(_)
        | Item::Value(
            Value::Integer(_)
            | Value::Float(_)
            | Value::Boolean(_)
            | Value::Datetime(_)
            | Value::Array(_),
        ) => None,
    }
}

pub(crate) fn doc_has_no_libraries(doc: &DocumentMut) -> bool {
    doc.get("libraries")
        .and_then(Item::as_table_like)
        .is_none_or(TableLike::is_empty)
}

pub(crate) fn doc_has_default_library(doc: &DocumentMut) -> bool {
    doc.get("default_library")
        .and_then(Item::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

pub(crate) fn resolve_target_library_for_write_doc(
    doc: &DocumentMut,
    explicit: Option<&str>,
) -> Result<String, FesError> {
    if let Some(lib) = explicit {
        let trimmed = lib.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("invalid library name '{lib}'"),
            ));
        }
        return Ok(trimmed.to_owned());
    }
    if let Some(def) = doc.get("default_library").and_then(Item::as_str) {
        if !def.trim().is_empty() {
            return Ok(def.to_owned());
        }
    }
    if let Some(libs) = doc.get("libraries").and_then(Item::as_table_like) {
        if libs.len() == 1 {
            if let Some((only, _)) = libs.iter().next() {
                return Ok(only.to_owned());
            }
        }
        if libs.len() > 1 {
            let candidates: Vec<String> = libs.iter().map(|(k, _)| k.to_owned()).collect();
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "multiple libraries configured ({}); specify one with --library <name>",
                    candidates.join(", ")
                ),
            )
            .with_did_you_mean(candidates));
        }
    }
    Ok("default".to_owned())
}

pub(crate) fn resolve_target_library_for_remove_doc(
    doc: &DocumentMut,
    kb_name: &str,
    explicit: Option<&str>,
) -> Result<String, FesError> {
    let libs = doc
        .get("libraries")
        .and_then(Item::as_table_like)
        .ok_or_else(|| FesError::new(ErrorCode::KbNotFound, "no libraries configured in config"))?;
    if let Some(lib) = explicit {
        if !libs.contains_key(lib) {
            let candidates: Vec<String> = libs.iter().map(|(k, _)| k.to_owned()).collect();
            return Err(FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{lib}' not found in user config"),
            )
            .with_did_you_mean(candidates));
        }
        return Ok(lib.to_owned());
    }
    if let Some(def) = doc.get("default_library").and_then(Item::as_str) {
        if libs
            .get(def)
            .and_then(Item::as_table_like)
            .is_some_and(|t| t.contains_key(kb_name))
        {
            return Ok(def.to_owned());
        }
    }
    let matches: Vec<String> = libs
        .iter()
        .filter(|(_, val)| val.as_table_like().is_some_and(|t| t.contains_key(kb_name)))
        .map(|(k, _)| k.to_owned())
        .collect();
    match matches.len() {
        0 => Err(FesError::new(
            ErrorCode::KbNotFound,
            format!("KB '{kb_name}' not found in any configured library"),
        )),
        1 => Ok(matches[0].clone()),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "KB '{kb_name}' exists in multiple libraries ({}); specify --library <name>",
                matches.join(", ")
            ),
        )
        .with_did_you_mean(matches)),
    }
}

pub(crate) fn canonicalize_config_kb_path(config_dir: Option<&Path>, raw: &str) -> PathBuf {
    let joined = resolve_config_kb_path(config_dir, raw);
    canonicalize_best_effort(&joined)
}

/// Resolves symlinks via `canonicalize`, falling back to canonicalizing the deepest existing
/// ancestor plus normalized lexical suffix so deleted files/dirs still match reliably.
pub(crate) fn canonicalize_best_effort(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut stack: Vec<std::path::Component<'_>> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(stack.last(), Some(std::path::Component::Normal(_))) {
                    stack.pop();
                } else {
                    stack.push(comp);
                }
            }
            std::path::Component::Prefix(_)
            | std::path::Component::RootDir
            | std::path::Component::Normal(_) => stack.push(comp),
        }
    }
    let cleaned: PathBuf = stack.iter().collect();
    if let Ok(canon) = std::fs::canonicalize(&cleaned) {
        return canon;
    }
    let mut suffix = Vec::new();
    let mut cur = cleaned.as_path();
    while let (Some(parent), Some(name)) = (cur.parent(), cur.file_name()) {
        suffix.push(name.to_os_string());
        if !parent.as_os_str().is_empty() {
            if let Ok(mut base) = std::fs::canonicalize(parent) {
                for seg in suffix.into_iter().rev() {
                    base.push(seg);
                }
                return base;
            }
        }
        cur = parent;
    }
    cleaned
}

fn replace_formatted_string(target: &mut Formatted<String>, new_val: &str) {
    let decor = target.decor().clone();
    let mut updated = Formatted::new(new_val.to_owned());
    *updated.decor_mut() = decor;
    *target = updated;
}

pub(crate) struct UpsertDocKbParams<'a> {
    pub target_lib: &'a str,
    pub name: &'a str,
    pub canon_kb: &'a Path,
    pub canon_str: &'a str,
    pub config_dir: Option<&'a Path>,
    pub force: bool,
}

fn ensure_no_duplicate_path_alias(
    lib_tbl: &dyn TableLike,
    params: &UpsertDocKbParams<'_>,
) -> Result<(), FesError> {
    if params.force {
        return Ok(());
    }
    for (other_kb, other_item) in lib_tbl.iter() {
        if other_kb == params.name {
            continue;
        }
        if let Some(other_raw) = extract_doc_kb_path_str(other_item) {
            let other_canon = canonicalize_config_kb_path(params.config_dir, other_raw);
            if other_canon == params.canon_kb {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "KB path '{}' is already registered as '{other_kb}' in library '{}'",
                        params.canon_kb.display(),
                        params.target_lib
                    ),
                )
                .with_suggestion(
                    "Reuse the existing KB name, remove it first, or pass --force (or --replace) to allow a duplicate path alias.",
                ));
            }
        }
    }
    Ok(())
}

/// Inserts or updates a KB entry inside `[libraries.<target_lib>]`, preserving inline tables,
/// extra table keys, and inline `#` comments. Refuses accidental overwrites of differing paths
/// and duplicate canonical path aliases under another KB name in the same library unless `force`.
pub(crate) fn upsert_doc_kb_entry(
    lib_tbl: &mut dyn TableLike,
    params: &UpsertDocKbParams<'_>,
) -> Result<(&'static str, Option<String>), FesError> {
    ensure_no_duplicate_path_alias(lib_tbl, params)?;
    let UpsertDocKbParams {
        target_lib,
        name,
        canon_kb,
        canon_str,
        config_dir,
        force,
    } = *params;

    let existing_check = match lib_tbl.get(name) {
        Some(item) => {
            let Some(old_raw) = extract_doc_kb_path_str(item) else {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("existing KB entry '{name}' must be a path string or table"),
                ));
            };
            let old_canon = canonicalize_config_kb_path(config_dir, old_raw);
            let differs = old_canon != canon_kb;
            if differs && !force {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "KB '{name}' is already registered in library '{target_lib}' pointing to '{old_raw}'"
                    ),
                )
                .with_suggestion(
                    "Pass --force (or --replace) to overwrite the existing KB registration.",
                ));
            }
            Some((differs, old_raw.to_owned()))
        }
        None => None,
    };

    match lib_tbl.get_mut(name) {
        Some(Item::Value(Value::InlineTable(inline))) => {
            if let Some(Value::String(s)) = inline.get_mut("path") {
                replace_formatted_string(s, canon_str);
            } else {
                inline.insert("path", Value::from(canon_str));
            }
            let replaced = existing_check.and_then(|(differs, old_raw)| {
                differs.then(|| format!("previous path '{old_raw}'"))
            });
            Ok(("updated", replaced))
        }
        Some(Item::Table(tbl)) => {
            if let Some(Item::Value(Value::String(s))) = tbl.get_mut("path") {
                replace_formatted_string(s, canon_str);
            } else {
                tbl.insert("path", toml_edit::value(canon_str));
            }
            let replaced = existing_check.and_then(|(differs, old_raw)| {
                differs.then(|| format!("previous path '{old_raw}'"))
            });
            Ok(("updated", replaced))
        }
        Some(Item::Value(Value::String(existing))) => {
            replace_formatted_string(existing, canon_str);
            let replaced = existing_check.and_then(|(differs, old_raw)| {
                differs.then(|| format!("previous path '{old_raw}'"))
            });
            Ok(("updated", replaced))
        }
        Some(_) => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("existing KB entry '{name}' must be a path string or table"),
        )),
        None => {
            lib_tbl.insert(name, toml_edit::value(canon_str));
            Ok(("added", None))
        }
    }
}
