use crate::fs_lock::ConfigWriteLock;
use crate::library::expand_tilde;
use crate::registry::resolve_target_library_for_write;
use crate::registry_helpers::{
    ensure_table_field, extract_kb_path_str, read_or_empty_config_table, require_config_path_in,
    resolve_input_path, save_user_config, validate_kb_name,
};
use crate::undo_log::UndoLog;
use fes2_model::{ErrorCode, FesError, ImportedKbEntry, KbImportV1Outcome, KbSchema};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
struct LegacyV1Config {
    knowledge_bases: Vec<LegacyV1KbEntry>,
}

#[derive(Debug, Deserialize)]
struct LegacyV1KbEntry {
    name: String,
    path: String,
    #[serde(default)]
    read_only: Option<bool>,
    #[serde(default)]
    description: Option<String>,
}

enum PreparedV1Entry {
    Valid {
        kb: String,
        raw_path: String,
        canon_dir: PathBuf,
        read_only: Option<bool>,
        description: Option<String>,
    },
    Missing {
        kb: String,
        raw_path: String,
        resolved_path: PathBuf,
        read_only: Option<bool>,
        description: Option<String>,
        reason: String,
    },
}

#[derive(Default)]
struct ImportCounts {
    added: usize,
    existing: usize,
    conflict: usize,
    skipped: usize,
}

/// Imports a legacy v1 `config.yaml` `knowledge_bases` registry into `[libraries.<target>]` atomically.
pub fn import_v1_registry(
    cwd: &Path,
    v1_config_path: &Path,
    library: Option<&str>,
    dry_run: bool,
    skip_missing: bool,
) -> Result<KbImportV1Outcome, FesError> {
    let canon_src = resolve_v1_config_file(cwd, v1_config_path)?;
    let parsed = parse_v1_config(&canon_src)?;
    let base_dir = canon_src.parent().unwrap_or(cwd);
    let prepared = prepare_v1_entries(base_dir, &canon_src, parsed.knowledge_bases, skip_missing)?;

    let config_path = require_config_path_in(cwd)?;
    let _lock = if dry_run {
        None
    } else {
        Some(ConfigWriteLock::acquire(&config_path)?)
    };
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

    let (entries, counts) = apply_v1_entries(lib_tbl, prepared);

    if !dry_run && counts.added > 0 {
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

    Ok(KbImportV1Outcome {
        config_path: config_path.to_string_lossy().into_owned(),
        source_config: canon_src.to_string_lossy().into_owned(),
        library: target_lib,
        dry_run,
        skip_missing,
        added_count: counts.added,
        existing_count: counts.existing,
        conflict_count: counts.conflict,
        skipped_count: counts.skipped,
        entries,
    })
}

fn resolve_v1_config_file(cwd: &Path, path: &Path) -> Result<PathBuf, FesError> {
    let resolved = resolve_input_path(cwd, path);
    let canon = std::fs::canonicalize(&resolved).map_err(|err| {
        FesError::new(
            ErrorCode::NotFound,
            format!(
                "v1 config '{}' could not be opened: {err}",
                resolved.display()
            ),
        )
    })?;
    if !canon.is_file() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("v1 config '{}' is not a file", canon.display()),
        ));
    }
    Ok(canon)
}

fn parse_v1_config(canon_src: &Path) -> Result<LegacyV1Config, FesError> {
    let raw = std::fs::read_to_string(canon_src).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", canon_src.display()),
        )
    })?;
    serde_yaml::from_str::<LegacyV1Config>(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid legacy v1 config '{}': {err}", canon_src.display()),
        )
    })
}

fn prepare_v1_entries(
    base_dir: &Path,
    canon_src: &Path,
    raw_entries: Vec<LegacyV1KbEntry>,
    skip_missing: bool,
) -> Result<Vec<PreparedV1Entry>, FesError> {
    let mut prepared = Vec::with_capacity(raw_entries.len());
    let mut seen_names = BTreeSet::new();
    for entry in raw_entries {
        prepared.push(prepare_single_v1_entry(
            base_dir,
            canon_src,
            entry,
            skip_missing,
            &mut seen_names,
        )?);
    }
    Ok(prepared)
}

fn prepare_single_v1_entry(
    base_dir: &Path,
    canon_src: &Path,
    entry: LegacyV1KbEntry,
    skip_missing: bool,
    seen_names: &mut BTreeSet<String>,
) -> Result<PreparedV1Entry, FesError> {
    validate_kb_name(&entry.name)?;
    if !seen_names.insert(entry.name.clone()) {
        return Err(FesError::new(
            ErrorCode::DuplicateId,
            format!(
                "duplicate KB name '{}' in '{}'",
                entry.name,
                canon_src.display()
            ),
        ));
    }
    let raw_path = entry.path.trim().to_owned();
    if raw_path.is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "KB '{}' in '{}' has an empty path",
                entry.name,
                canon_src.display()
            ),
        ));
    }
    let description = clean_opt_str(entry.description);
    let resolved_kb = resolve_input_path(base_dir, Path::new(&raw_path));
    match std::fs::canonicalize(&resolved_kb) {
        Ok(canon_dir) if canon_dir.is_dir() => {
            let kb_yaml = canon_dir.join("kb.yaml");
            if !kb_yaml.is_file() {
                if skip_missing {
                    return Ok(PreparedV1Entry::Missing {
                        kb: entry.name,
                        raw_path,
                        resolved_path: canon_dir,
                        read_only: entry.read_only,
                        description,
                        reason: "missing kb.yaml (unmigrated directory)".to_owned(),
                    });
                }
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "KB '{}' at '{}' is missing kb.yaml",
                        entry.name,
                        canon_dir.display()
                    ),
                )
                .with_suggestion(
                    "Run `fes migrate` on the directory first, or pass --skip-missing to skip unmigrated directories.",
                ));
            }
            let raw_yaml = std::fs::read_to_string(&kb_yaml).map_err(|err| {
                FesError::new(
                    ErrorCode::IoError,
                    format!("failed reading '{}': {err}", kb_yaml.display()),
                )
            })?;
            KbSchema::parse_yaml(&raw_yaml)?;
            Ok(PreparedV1Entry::Valid {
                kb: entry.name,
                raw_path,
                canon_dir,
                read_only: entry.read_only,
                description,
            })
        }
        Ok(non_dir) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "KB '{}' path '{}' is not a directory",
                entry.name,
                non_dir.display()
            ),
        )),
        Err(err) if skip_missing => Ok(PreparedV1Entry::Missing {
            kb: entry.name,
            raw_path,
            resolved_path: resolved_kb,
            read_only: entry.read_only,
            description,
            reason: format!("missing directory: {err}"),
        }),
        Err(err) => Err(FesError::new(
            ErrorCode::KbNotFound,
            format!(
                "KB '{}' path '{}' does not exist: {err}",
                entry.name,
                resolved_kb.display()
            ),
        )
        .with_suggestion("Pass --skip-missing to skip non-existent KB directories.")),
    }
}

fn apply_v1_entries(
    lib_tbl: &mut toml::Table,
    prepared: Vec<PreparedV1Entry>,
) -> (Vec<ImportedKbEntry>, ImportCounts) {
    let mut entries = Vec::with_capacity(prepared.len());
    let mut counts = ImportCounts::default();
    for item in prepared {
        match item {
            PreparedV1Entry::Missing {
                kb,
                raw_path,
                resolved_path,
                read_only,
                description,
                reason,
            } => {
                counts.skipped += 1;
                entries.push(ImportedKbEntry {
                    kb,
                    raw_path,
                    path: resolved_path.to_string_lossy().into_owned(),
                    action: "skipped".to_owned(),
                    read_only,
                    description,
                    reason: Some(reason),
                });
            }
            PreparedV1Entry::Valid {
                kb,
                raw_path,
                canon_dir,
                read_only,
                description,
            } => {
                let path_str = canon_dir.to_string_lossy().into_owned();
                if let Some(existing_val) = lib_tbl.get(&kb) {
                    let existing_canon = extract_kb_path_str(existing_val).map(|raw| {
                        let exp = expand_tilde(raw);
                        std::fs::canonicalize(&exp).unwrap_or(exp)
                    });
                    if existing_canon.as_ref() == Some(&canon_dir) {
                        counts.existing += 1;
                        entries.push(ImportedKbEntry {
                            kb,
                            raw_path,
                            path: path_str,
                            action: "existing".to_owned(),
                            read_only,
                            description,
                            reason: (read_only == Some(true)).then(|| {
                                "note: read_only=true is not enforced by fes2 config.toml"
                                    .to_owned()
                            }),
                        });
                    } else {
                        counts.conflict += 1;
                        let existing_str = extract_kb_path_str(existing_val).unwrap_or("<invalid>");
                        entries.push(ImportedKbEntry {
                            kb,
                            raw_path,
                            path: path_str,
                            action: "conflict".to_owned(),
                            read_only,
                            description,
                            reason: Some(format!("already registered at '{existing_str}'")),
                        });
                    }
                } else {
                    lib_tbl.insert(kb.clone(), toml::Value::String(path_str.clone()));
                    counts.added += 1;
                    entries.push(ImportedKbEntry {
                        kb,
                        raw_path,
                        path: path_str,
                        action: "added".to_owned(),
                        read_only,
                        description,
                        reason: (read_only == Some(true)).then(|| {
                            "note: read_only=true is not enforced by fes2 config.toml".to_owned()
                        }),
                    });
                }
            }
        }
    }
    (entries, counts)
}

fn clean_opt_str(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}
