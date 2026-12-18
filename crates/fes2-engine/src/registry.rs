use crate::fs_lock::ConfigWriteLock;
use crate::library::{resolve_config_kb_path, LocalLibraryToml};
pub use crate::registry_helpers::save_user_config;
use crate::registry_helpers::{
    collect_kb_dirs_recursive, ensure_table_field, extract_kb_path_str, extract_string_array,
    read_config_table, read_or_empty_config_table, read_or_empty_config_table_for_write,
    require_config_path, require_config_path_in, resolve_and_validate_kb_dir, resolve_input_path,
    resolve_library_toml_target, save_user_config_inner, upsert_kb_entry, validate_kb_name,
};
use crate::undo_log::UndoLog;
use fes2_model::{
    DiscoveredKbEntry, ErrorCode, FesError, KbDiscoverOutcome, KbListOutcome,
    KbRegistryWriteOutcome, LibraryTrustOutcome, RegisteredKbEntry,
};
use std::path::Path;

/// Lists KBs registered in operator config (`$FES2_CONFIG` or `~/.config/fes2/config.toml`).
pub fn list_registered_kbs(library_filter: Option<&str>) -> Result<KbListOutcome, FesError> {
    let config_path = require_config_path()?;
    if !config_path.is_file() {
        return Ok(KbListOutcome {
            config_path: config_path.to_string_lossy().into_owned(),
            default_library: None,
            trusted_library_files: Vec::new(),
            kbs: Vec::new(),
        });
    }
    let root = read_config_table(&config_path)?;
    let default_library = root
        .get("default_library")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let trusted_library_files = extract_string_array(&root, "trusted_library_files");
    let libs = root.get("libraries").and_then(toml::Value::as_table);

    if let Some(lib_name) = library_filter {
        let Some(libs_tbl) = libs else {
            return Err(FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{lib_name}' not found in user config"),
            ));
        };
        if !libs_tbl.contains_key(lib_name) {
            let avail: Vec<String> = libs_tbl.keys().cloned().collect();
            return Err(FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{lib_name}' not found in user config"),
            )
            .with_did_you_mean(avail));
        }
    }

    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let mut kbs = Vec::new();
    if let Some(libs_tbl) = libs {
        for (lib_name, lib_val) in libs_tbl {
            if library_filter.is_some_and(|f| f != lib_name) {
                continue;
            }
            let Some(kb_tbl) = lib_val.as_table() else {
                continue;
            };
            let is_default = default_library.as_deref() == Some(lib_name.as_str());
            for (kb_name, kb_val) in kb_tbl {
                let Some(raw_path) = extract_kb_path_str(kb_val) else {
                    continue;
                };
                let joined = resolve_config_kb_path(config_dir, raw_path);
                let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
                let exists = resolved.join("kb.yaml").is_file() || resolved.is_dir();
                kbs.push(RegisteredKbEntry {
                    library: lib_name.clone(),
                    kb: kb_name.clone(),
                    path: raw_path.to_owned(),
                    resolved_path: resolved.to_string_lossy().into_owned(),
                    exists,
                    is_default_library: is_default,
                });
            }
        }
    }

    Ok(KbListOutcome {
        config_path: config_path.to_string_lossy().into_owned(),
        default_library,
        trusted_library_files,
        kbs,
    })
}

/// Registers or updates a KB path under `[libraries.<library>]` atomically.
pub fn add_registered_kb(
    cwd: &Path,
    name: &str,
    path: &Path,
    library: Option<&str>,
) -> Result<KbRegistryWriteOutcome, FesError> {
    add_registered_kb_with_force(cwd, name, path, library, false)
}

/// Registers or updates a KB path under `[libraries.<library>]` atomically, refusing lossy
/// rewrites of unparseable host `config.toml` files unless `force` is true.
pub fn add_registered_kb_with_force(
    cwd: &Path,
    name: &str,
    path: &Path,
    library: Option<&str>,
    force: bool,
) -> Result<KbRegistryWriteOutcome, FesError> {
    validate_kb_name(name)?;
    let canon_kb = resolve_and_validate_kb_dir(cwd, path)?;
    let canon_str = canon_kb.to_string_lossy().into_owned();
    let config_path = require_config_path_in(cwd)?;
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let (mut root, replaced) = read_or_empty_config_table_for_write(&config_path, force)?;
    let target_lib = resolve_target_library_for_write(&root, library)?;

    let had_no_libraries = root
        .get("libraries")
        .and_then(toml::Value::as_table)
        .is_none_or(toml::Table::is_empty);
    let has_default = root
        .get("default_library")
        .and_then(toml::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());

    let libs_tbl = ensure_table_field(&mut root, "libraries", &config_path)?;
    let lib_tbl = ensure_table_field(libs_tbl, &target_lib, &config_path)?;

    let action = upsert_kb_entry(lib_tbl, name, &canon_str)?;
    if had_no_libraries && !has_default {
        root.insert(
            "default_library".to_owned(),
            toml::Value::String(target_lib.clone()),
        );
    }

    let mut undo = UndoLog::new();
    if let Err(err) =
        save_user_config_inner(&config_path, &root, &[], replaced.is_some(), &mut undo)
    {
        return Err(undo.attach_rollback_to_error(err));
    }
    undo.commit();
    Ok(KbRegistryWriteOutcome {
        action: action.to_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        library: target_lib,
        kb: name.to_owned(),
        path: canon_str,
        replaced,
    })
}

/// Removes a KB entry from `[libraries.<library>]` atomically, preserving sibling tables/keys.
pub fn remove_registered_kb(
    name: &str,
    library: Option<&str>,
) -> Result<KbRegistryWriteOutcome, FesError> {
    validate_kb_name(name)?;
    let config_path = require_config_path()?;
    if !config_path.is_file() {
        return Err(FesError::new(
            ErrorCode::KbNotFound,
            format!("config file '{}' does not exist", config_path.display()),
        ));
    }
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let mut root = read_config_table(&config_path)?;
    let target_lib = resolve_target_library_for_remove(&root, name, library)?;
    let libs_tbl = root
        .get_mut("libraries")
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| FesError::new(ErrorCode::KbNotFound, "no libraries configured in config"))?;
    let lib_tbl = libs_tbl
        .get_mut(&target_lib)
        .and_then(toml::Value::as_table_mut)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{target_lib}' not found in user config"),
            )
        })?;
    let removed = lib_tbl.remove(name).ok_or_else(|| {
        FesError::new(
            ErrorCode::KbNotFound,
            format!("KB '{name}' not found in library '{target_lib}'"),
        )
        .with_did_you_mean(lib_tbl.keys().cloned().collect())
    })?;
    let removed_path = extract_kb_path_str(&removed).unwrap_or_default().to_owned();

    let allowed = [(target_lib.clone(), name.to_owned())];
    let mut undo = UndoLog::new();
    if let Err(err) = save_user_config(&config_path, &root, &allowed, &mut undo) {
        return Err(undo.attach_rollback_to_error(err));
    }
    undo.commit();
    Ok(KbRegistryWriteOutcome {
        action: "removed".to_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        library: target_lib,
        kb: name.to_owned(),
        path: removed_path,
        replaced: None,
    })
}

/// Discovers `kb.yaml` directories under `root_dir` and registers newly found KBs atomically.
pub fn discover_and_register_kbs(
    cwd: &Path,
    root_dir: &Path,
    library: Option<&str>,
) -> Result<KbDiscoverOutcome, FesError> {
    let resolved_root = resolve_input_path(cwd, root_dir);
    let canon_root = std::fs::canonicalize(&resolved_root).map_err(|err| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "discovery root '{}' could not be opened: {err}",
                resolved_root.display()
            ),
        )
    })?;
    if !canon_root.is_dir() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "discovery root '{}' is not a directory",
                canon_root.display()
            ),
        ));
    }

    let mut found_kbs = Vec::new();
    collect_kb_dirs_recursive(&canon_root, &mut found_kbs)?;

    let config_path = require_config_path_in(cwd)?;
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let mut cfg_root = read_or_empty_config_table(&config_path)?;
    let target_lib = resolve_target_library_for_write(&cfg_root, library)?;
    let had_no_libraries = cfg_root
        .get("libraries")
        .and_then(toml::Value::as_table)
        .is_none_or(toml::Table::is_empty);
    let has_default = cfg_root
        .get("default_library")
        .and_then(toml::Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());

    let libs_tbl = ensure_table_field(&mut cfg_root, "libraries", &config_path)?;
    let lib_tbl = ensure_table_field(libs_tbl, &target_lib, &config_path)?;

    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let mut discovered = Vec::new();
    let mut added_count = 0usize;
    let mut existing_count = 0usize;
    for (kb_name, kb_dir) in found_kbs {
        let kb_dir_str = kb_dir.to_string_lossy().into_owned();
        if let Some(existing_val) = lib_tbl.get(&kb_name) {
            let existing_canon = extract_kb_path_str(existing_val).map(|raw| {
                let joined = resolve_config_kb_path(config_dir, raw);
                std::fs::canonicalize(&joined).unwrap_or(joined)
            });
            if existing_canon.as_ref() == Some(&kb_dir) {
                existing_count += 1;
                discovered.push(DiscoveredKbEntry {
                    kb: kb_name,
                    path: kb_dir_str,
                    action: "existing".to_owned(),
                });
            } else {
                discovered.push(DiscoveredKbEntry {
                    kb: kb_name,
                    path: kb_dir_str,
                    action: "conflict".to_owned(),
                });
            }
        } else {
            lib_tbl.insert(kb_name.clone(), toml::Value::String(kb_dir_str.clone()));
            added_count += 1;
            discovered.push(DiscoveredKbEntry {
                kb: kb_name,
                path: kb_dir_str,
                action: "added".to_owned(),
            });
        }
    }

    if added_count > 0 {
        if had_no_libraries && !has_default {
            cfg_root.insert(
                "default_library".to_owned(),
                toml::Value::String(target_lib.clone()),
            );
        }
        let mut undo = UndoLog::new();
        if let Err(err) = save_user_config(&config_path, &cfg_root, &[], &mut undo) {
            return Err(undo.attach_rollback_to_error(err));
        }
        undo.commit();
    }

    Ok(KbDiscoverOutcome {
        config_path: config_path.to_string_lossy().into_owned(),
        library: target_lib,
        root: canon_root.to_string_lossy().into_owned(),
        added_count,
        existing_count,
        discovered,
    })
}

/// Adds canonical `.fes2-library.toml` path to `trusted_library_files` atomically.
pub fn trust_library_file(
    cwd: &Path,
    explicit_path: Option<&Path>,
) -> Result<LibraryTrustOutcome, FesError> {
    let toml_path = resolve_library_toml_target(cwd, explicit_path)?;
    let canonical_toml = std::fs::canonicalize(&toml_path).map_err(|err| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "library manifest '{}' not found: {err}",
                toml_path.display()
            ),
        )
    })?;
    let raw_lib = std::fs::read_to_string(&canonical_toml).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", canonical_toml.display()),
        )
    })?;
    let parsed_lib: LocalLibraryToml = toml::from_str(&raw_lib).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "invalid .fes2-library.toml '{}': {err}",
                canonical_toml.display()
            ),
        )
    })?;

    let config_path = require_config_path_in(cwd)?;
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let mut root = read_or_empty_config_table(&config_path)?;
    let canonical_str = canonical_toml.to_string_lossy().into_owned();

    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let already_trusted = match root.get_mut("trusted_library_files") {
        Some(toml::Value::Array(arr)) => {
            let exists = arr.iter().any(|item| {
                item.as_str().is_some_and(|raw| {
                    let joined = resolve_config_kb_path(config_dir, raw);
                    let cand = std::fs::canonicalize(&joined).unwrap_or(joined);
                    cand == canonical_toml
                })
            });
            if !exists {
                arr.push(toml::Value::String(canonical_str.clone()));
            }
            exists
        }
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "'trusted_library_files' in '{}' must be an array",
                    config_path.display()
                ),
            ));
        }
        None => {
            root.insert(
                "trusted_library_files".to_owned(),
                toml::Value::Array(vec![toml::Value::String(canonical_str.clone())]),
            );
            false
        }
    };

    if !already_trusted {
        let mut undo = UndoLog::new();
        if let Err(err) = save_user_config(&config_path, &root, &[], &mut undo) {
            return Err(undo.attach_rollback_to_error(err));
        }
        undo.commit();
    }

    Ok(LibraryTrustOutcome {
        config_path: config_path.to_string_lossy().into_owned(),
        trusted_file: canonical_str,
        library: parsed_lib.library,
        already_trusted,
    })
}

pub(crate) fn resolve_target_library_for_write(
    root: &toml::Table,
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
    if let Some(def) = root.get("default_library").and_then(toml::Value::as_str) {
        if !def.trim().is_empty() {
            return Ok(def.to_owned());
        }
    }
    if let Some(libs) = root.get("libraries").and_then(toml::Value::as_table) {
        if libs.len() == 1 {
            if let Some(only) = libs.keys().next() {
                return Ok(only.clone());
            }
        }
        if libs.len() > 1 {
            let candidates: Vec<String> = libs.keys().cloned().collect();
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

fn resolve_target_library_for_remove(
    root: &toml::Table,
    kb_name: &str,
    explicit: Option<&str>,
) -> Result<String, FesError> {
    let libs = root
        .get("libraries")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| FesError::new(ErrorCode::KbNotFound, "no libraries configured in config"))?;
    if let Some(lib) = explicit {
        if !libs.contains_key(lib) {
            return Err(FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{lib}' not found in user config"),
            )
            .with_did_you_mean(libs.keys().cloned().collect()));
        }
        return Ok(lib.to_owned());
    }
    if let Some(def) = root.get("default_library").and_then(toml::Value::as_str) {
        if libs
            .get(def)
            .and_then(toml::Value::as_table)
            .is_some_and(|t| t.contains_key(kb_name))
        {
            return Ok(def.to_owned());
        }
    }
    let matches: Vec<String> = libs
        .iter()
        .filter(|(_, val)| val.as_table().is_some_and(|t| t.contains_key(kb_name)))
        .map(|(k, _)| k.clone())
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
