use crate::fs_lock::ConfigWriteLock;
use crate::library::{resolve_config_kb_path, LocalLibraryToml};
use crate::registry_doc::{
    canonicalize_config_kb_path, doc_has_default_library, doc_has_no_libraries, ensure_doc_table,
    extract_doc_kb_path_str, read_config_doc, read_or_empty_config_doc,
    read_or_empty_config_doc_for_write, resolve_target_library_for_remove_doc,
    resolve_target_library_for_write_doc, save_user_config_doc, upsert_doc_kb_entry,
    UpsertDocKbParams,
};
pub use crate::registry_helpers::save_user_config;
use crate::registry_helpers::{
    collect_kb_dirs_recursive, extract_kb_path_str, extract_string_array, read_config_table,
    require_config_path, require_config_path_in, resolve_and_validate_kb_dir, resolve_input_path,
    resolve_library_toml_target, validate_kb_name,
};
use crate::undo_log::UndoLog;
use fes2_model::{
    DiscoveredKbEntry, ErrorCode, FesError, KbDiscoverOutcome, KbListOutcome,
    KbRegistryWriteOutcome, LibraryListOutcome, LibraryTrustOutcome, LibraryUntrustOutcome,
    RegisteredKbEntry, RegisteredLibrarySummary, TrustedLibraryFileInfo,
};
use std::path::{Path, PathBuf};
use toml_edit::{Array, Item, Value};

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

/// Lists configured `[libraries.*]` groups and `trusted_library_files` from operator config.
pub fn list_registered_libraries() -> Result<LibraryListOutcome, FesError> {
    let config_path = require_config_path()?;
    if !config_path.is_file() {
        return Ok(LibraryListOutcome {
            config_path: config_path.to_string_lossy().into_owned(),
            default_library: None,
            libraries: Vec::new(),
            trusted_library_files: Vec::new(),
        });
    }
    let root = read_config_table(&config_path)?;
    let default_library = root
        .get("default_library")
        .and_then(toml::Value::as_str)
        .map(str::to_owned);
    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());

    let mut libraries = Vec::new();
    if let Some(libs_tbl) = root.get("libraries").and_then(toml::Value::as_table) {
        for (lib_name, lib_val) in libs_tbl {
            let Some(kb_tbl) = lib_val.as_table() else {
                continue;
            };
            let mut kbs: Vec<String> = kb_tbl
                .iter()
                .filter_map(|(k, v)| extract_kb_path_str(v).map(|_| k.clone()))
                .collect();
            kbs.sort();
            libraries.push(RegisteredLibrarySummary {
                name: lib_name.clone(),
                is_default: default_library.as_deref() == Some(lib_name.as_str()),
                kb_count: kbs.len(),
                kbs,
            });
        }
    }

    let trusted_library_files = extract_string_array(&root, "trusted_library_files")
        .into_iter()
        .map(|raw| {
            let joined = resolve_config_kb_path(config_dir, &raw);
            let resolved = std::fs::canonicalize(&joined).unwrap_or(joined);
            let exists = resolved.is_file();
            let library_name = exists
                .then(|| std::fs::read_to_string(&resolved).ok())
                .flatten()
                .and_then(|txt| toml::from_str::<LocalLibraryToml>(&txt).ok())
                .map(|m| m.library);
            TrustedLibraryFileInfo {
                path: raw,
                resolved_path: resolved.to_string_lossy().into_owned(),
                exists,
                library_name,
            }
        })
        .collect();

    Ok(LibraryListOutcome {
        config_path: config_path.to_string_lossy().into_owned(),
        default_library,
        libraries,
        trusted_library_files,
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

/// Registers or updates a KB path under `[libraries.<library>]` atomically, preserving comments,
/// whitespace, and inline tables via `toml_edit`. Refuses accidental overwrites, duplicate
/// canonical path aliases within the same library, and unparseable host config rewrites unless `force`.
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
    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let (mut doc, corrupt_replaced) = read_or_empty_config_doc_for_write(&config_path, force)?;
    let target_lib = resolve_target_library_for_write_doc(&doc, library)?;

    let had_no_libraries = doc_has_no_libraries(&doc);
    let has_default = doc_has_default_library(&doc);
    if had_no_libraries && !has_default {
        doc.insert("default_library", toml_edit::value(target_lib.clone()));
    }

    let libs_tbl = ensure_doc_table(doc.as_table_mut(), "libraries", &config_path, true)?;
    let lib_tbl = ensure_doc_table(libs_tbl, &target_lib, &config_path, false)?;

    let (action, entry_replaced) = upsert_doc_kb_entry(
        lib_tbl,
        &UpsertDocKbParams {
            target_lib: &target_lib,
            name,
            canon_kb: &canon_kb,
            canon_str: &canon_str,
            config_dir,
            force,
        },
    )?;

    let mut undo = UndoLog::new();
    if let Err(err) = save_user_config_doc(
        &config_path,
        &doc,
        &[],
        corrupt_replaced.is_some(),
        &mut undo,
    ) {
        return Err(undo.attach_rollback_to_error(err));
    }
    undo.commit();
    Ok(KbRegistryWriteOutcome {
        action: action.to_owned(),
        config_path: config_path.to_string_lossy().into_owned(),
        library: target_lib,
        kb: name.to_owned(),
        path: canon_str,
        replaced: corrupt_replaced.or(entry_replaced),
    })
}

/// Removes a KB entry from `[libraries.<library>]` atomically, preserving sibling tables, keys,
/// comments, and inline formatting via `toml_edit`.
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
    let mut doc = read_config_doc(&config_path)?;
    let target_lib = resolve_target_library_for_remove_doc(&doc, name, library)?;
    let libs_tbl = doc
        .get_mut("libraries")
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| FesError::new(ErrorCode::KbNotFound, "no libraries configured in config"))?;
    let lib_tbl = libs_tbl
        .get_mut(&target_lib)
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::KbNotFound,
                format!("library '{target_lib}' not found in user config"),
            )
        })?;
    let removed = lib_tbl.remove(name).ok_or_else(|| {
        let candidates: Vec<String> = lib_tbl.iter().map(|(k, _)| k.to_owned()).collect();
        FesError::new(
            ErrorCode::KbNotFound,
            format!("KB '{name}' not found in library '{target_lib}'"),
        )
        .with_did_you_mean(candidates)
    })?;
    let removed_path = extract_doc_kb_path_str(&removed)
        .unwrap_or_default()
        .to_owned();

    let allowed = [(target_lib.clone(), name.to_owned())];
    let mut undo = UndoLog::new();
    if let Err(err) = save_user_config_doc(&config_path, &doc, &allowed, false, &mut undo) {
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
    let mut doc = read_or_empty_config_doc(&config_path)?;
    let target_lib = resolve_target_library_for_write_doc(&doc, library)?;
    let had_no_libraries = doc_has_no_libraries(&doc);
    let has_default = doc_has_default_library(&doc);

    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let (discovered, added_count, existing_count) =
        apply_discovered_kbs(&mut doc, &target_lib, &config_path, config_dir, found_kbs)?;

    if added_count > 0 {
        if had_no_libraries && !has_default {
            doc.insert("default_library", toml_edit::value(target_lib.clone()));
        }
        let mut undo = UndoLog::new();
        if let Err(err) = save_user_config_doc(&config_path, &doc, &[], false, &mut undo) {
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

fn apply_discovered_kbs(
    doc: &mut toml_edit::DocumentMut,
    target_lib: &str,
    config_path: &Path,
    config_dir: Option<&Path>,
    found_kbs: Vec<(String, PathBuf)>,
) -> Result<(Vec<DiscoveredKbEntry>, usize, usize), FesError> {
    let libs_tbl = ensure_doc_table(doc.as_table_mut(), "libraries", config_path, true)?;
    let lib_tbl = ensure_doc_table(libs_tbl, target_lib, config_path, false)?;
    let mut discovered = Vec::new();
    let mut added_count = 0usize;
    let mut existing_count = 0usize;
    for (kb_name, kb_dir) in found_kbs {
        let kb_dir_str = kb_dir.to_string_lossy().into_owned();
        if let Some(existing_val) = lib_tbl.get(&kb_name) {
            let existing_canon = extract_doc_kb_path_str(existing_val)
                .map(|raw| canonicalize_config_kb_path(config_dir, raw));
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
            lib_tbl.insert(&kb_name, toml_edit::value(kb_dir_str.clone()));
            added_count += 1;
            discovered.push(DiscoveredKbEntry {
                kb: kb_name,
                path: kb_dir_str,
                action: "added".to_owned(),
            });
        }
    }
    Ok((discovered, added_count, existing_count))
}

/// Adds canonical `.fes2-library.toml` path to `trusted_library_files` atomically via `toml_edit`.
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
    let mut doc = read_or_empty_config_doc(&config_path)?;
    let canonical_str = canonical_toml.to_string_lossy().into_owned();

    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());
    let already_trusted = match doc.get_mut("trusted_library_files") {
        Some(Item::Value(Value::Array(arr))) => {
            let exists = arr.iter().any(|item| {
                item.as_str().is_some_and(|raw| {
                    canonicalize_config_kb_path(config_dir, raw) == canonical_toml
                })
            });
            if !exists {
                arr.push(canonical_str.clone());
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
            let mut arr = Array::new();
            arr.push(canonical_str.clone());
            doc.insert("trusted_library_files", Item::Value(Value::Array(arr)));
            false
        }
    };

    if !already_trusted {
        let mut undo = UndoLog::new();
        if let Err(err) = save_user_config_doc(&config_path, &doc, &[], false, &mut undo) {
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

/// Removes a `.fes2-library.toml` entry from `trusted_library_files` atomically via `toml_edit`.
pub fn untrust_library_file(
    cwd: &Path,
    explicit_path: Option<&Path>,
) -> Result<LibraryUntrustOutcome, FesError> {
    let raw_explicit = explicit_path.map(|p| p.to_string_lossy().into_owned());
    let toml_path = resolve_library_toml_target(cwd, explicit_path)?;
    let canonical_toml = std::fs::canonicalize(&toml_path)
        .unwrap_or_else(|_| canonicalize_parent_if_exists(&toml_path));
    let library = std::fs::read_to_string(&canonical_toml)
        .ok()
        .and_then(|raw| toml::from_str::<LocalLibraryToml>(&raw).ok())
        .map(|m| m.library);

    let config_path = require_config_path_in(cwd)?;
    if !config_path.is_file() {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("config file '{}' does not exist", config_path.display()),
        ));
    }
    let _lock = ConfigWriteLock::acquire(&config_path)?;
    let mut doc = read_config_doc(&config_path)?;
    let config_dir = config_path.parent().filter(|p| !p.as_os_str().is_empty());

    let removed_count = match doc.get_mut("trusted_library_files") {
        Some(Item::Value(Value::Array(arr))) => {
            let mut remove_indices = Vec::new();
            for (idx, item) in arr.iter().enumerate() {
                if let Some(raw) = item.as_str() {
                    let cand = canonicalize_config_kb_path(config_dir, raw);
                    let raw_match = raw_explicit.as_deref() == Some(raw);
                    if cand == canonical_toml || cand == toml_path || raw_match {
                        remove_indices.push(idx);
                    }
                }
            }
            if remove_indices.is_empty() {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!(
                        "'{}' is not listed in trusted_library_files",
                        canonical_toml.display()
                    ),
                ));
            }
            let count = remove_indices.len();
            for idx in remove_indices.into_iter().rev() {
                arr.remove(idx);
            }
            count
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
            return Err(FesError::new(
                ErrorCode::NotFound,
                format!(
                    "'{}' is not listed in trusted_library_files",
                    canonical_toml.display()
                ),
            ));
        }
    };

    let mut undo = UndoLog::new();
    if let Err(err) = save_user_config_doc(&config_path, &doc, &[], false, &mut undo) {
        return Err(undo.attach_rollback_to_error(err));
    }
    undo.commit();

    Ok(LibraryUntrustOutcome {
        config_path: config_path.to_string_lossy().into_owned(),
        untrusted_file: canonical_toml.to_string_lossy().into_owned(),
        library,
        removed_count,
    })
}

fn canonicalize_parent_if_exists(path: &Path) -> PathBuf {
    if let (Some(parent), Some(fname)) = (path.parent(), path.file_name()) {
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            return canon_parent.join(fname);
        }
    }
    path.to_path_buf()
}
