//! Works out which library a command runs against. In order: `FES2_LIBRARY`, a `kb.yaml` at or
//! above the working directory, a `.fes2-library.toml` at or above it, then the default in the
//! user's `config.toml`. An untrusted `.fes2-library.toml` may not name KBs outside its directory.

use crate::library::archives_parse::{lexically_clean_path, shell_single_quote};
use crate::library::cache::{
    active_config_path_hint, compute_cache_db_path, env_non_empty, io_kind_to_error_code,
    load_user_config, resolve_config_kb_path,
};
use crate::library::{
    load_kb_handle, try_insert_kb_handle, KbMountOptions, KbPathConfig, LibraryContext,
    LocalLibraryToml, UserConfigToml,
};
use fes2_model::{validate_safe_name, EntryId, ErrorCode, FesError, UnreadableKb};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) enum DiscoveryPlan {
    NamedUserLibrary {
        lib_name: String,
        kb_map: BTreeMap<String, KbPathConfig>,
        config_dir: Option<PathBuf>,
    },
    LocalLibraryToml {
        toml_path: PathBuf,
        user_cfg: UserConfigToml,
        missing_config_err: Option<FesError>,
    },
    StandaloneKb {
        kb_dir: PathBuf,
    },
}

pub fn discover_library(
    cwd: &Path,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    discover_library_with_explicit_cwd(cwd, cache_dir_override, false)
}

pub fn discover_library_with_explicit_cwd(
    cwd: &Path,
    cache_dir_override: Option<&Path>,
    explicit_cwd: bool,
) -> Result<LibraryContext, FesError> {
    match resolve_discovery_plan(cwd, explicit_cwd)? {
        DiscoveryPlan::NamedUserLibrary {
            lib_name,
            kb_map,
            config_dir,
        } => load_named_user_library(
            &lib_name,
            &kb_map,
            config_dir.as_deref(),
            cache_dir_override,
        ),
        DiscoveryPlan::LocalLibraryToml {
            toml_path,
            user_cfg,
            missing_config_err,
        } => match load_from_library_toml(&toml_path, &user_cfg, cache_dir_override) {
            Ok(ctx) => Ok(ctx),
            Err(err) if err.code == ErrorCode::LibraryTrustViolation => {
                Err(missing_config_err.unwrap_or(err))
            }
            Err(err) => Err(err),
        },
        DiscoveryPlan::StandaloneKb { kb_dir } => load_standalone_kb(&kb_dir, cache_dir_override),
    }
}

/// Resolves canonical KB root directories for `cwd` using the exact same library discovery rules
/// as `discover_library`, without opening or parsing any `kb.yaml` files.
pub fn discover_library_roots(cwd: &Path) -> Result<Vec<PathBuf>, FesError> {
    let mut roots = match resolve_discovery_plan(cwd, false)? {
        DiscoveryPlan::NamedUserLibrary {
            kb_map, config_dir, ..
        } => collect_user_library_roots(&kb_map, config_dir.as_deref()),
        DiscoveryPlan::LocalLibraryToml {
            toml_path,
            user_cfg,
            missing_config_err,
        } => match collect_toml_library_roots(&toml_path, &user_cfg) {
            Ok(list) => list,
            Err(err) if err.code == ErrorCode::LibraryTrustViolation => {
                return Err(missing_config_err.unwrap_or(err));
            }
            Err(err) => return Err(err),
        },
        DiscoveryPlan::StandaloneKb { kb_dir } => {
            let canon = std::fs::canonicalize(&kb_dir).unwrap_or(kb_dir);
            if crate::library::schemaless::is_readable_kb_dir(&canon) {
                vec![canon]
            } else {
                Vec::new()
            }
        }
    };
    roots.sort();
    roots.dedup();
    Ok(roots)
}

fn load_user_config_tolerant() -> Result<(UserConfigToml, Option<FesError>), FesError> {
    match load_user_config() {
        Ok(cfg) => Ok((cfg, None)),
        Err(err) if err.code == ErrorCode::KbNotFound => {
            let mut empty = UserConfigToml::default();
            if let Some(extra) = std::env::var_os("FES2_TRUSTED_LIBRARY_FILES") {
                for item in std::env::split_paths(&extra) {
                    if !item.as_os_str().is_empty() {
                        empty
                            .trusted_library_files
                            .push(item.to_string_lossy().into_owned());
                    }
                }
            }
            Ok((empty, Some(err)))
        }
        Err(err) => Err(err),
    }
}

pub(crate) fn resolve_discovery_plan(
    cwd: &Path,
    explicit_cwd: bool,
) -> Result<DiscoveryPlan, FesError> {
    let canonical_cwd = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let (user_cfg, missing_config_err) = load_user_config_tolerant()?;

    if let Some(env_lib) = env_non_empty("FES2_LIBRARY") {
        if let Some(kb_map) = user_cfg.libraries.get(&env_lib).cloned() {
            return Ok(DiscoveryPlan::NamedUserLibrary {
                lib_name: env_lib,
                kb_map,
                config_dir: user_cfg.config_dir,
            });
        }
        if let Some(cfg_err) = missing_config_err {
            return Err(cfg_err);
        }
        let configured: Vec<String> = user_cfg.libraries.keys().cloned().collect();
        let cfg_hint = active_config_path_hint();
        return Err(FesError::new(
            ErrorCode::KbNotFound,
            format!("library '{env_lib}' (from FES2_LIBRARY) not found in user config"),
        )
        .with_did_you_mean(configured)
        .with_suggestion(format!(
            "Run `fes kb list` to inspect configured libraries in {cfg_hint}, or unset FES2_LIBRARY."
        )));
    }

    if let Some(kb_yaml_path) = find_ancestor_file(&canonical_cwd, "kb.yaml") {
        let kb_dir = kb_yaml_path.parent().unwrap_or(&canonical_cwd);
        let canon_kb_dir = std::fs::canonicalize(kb_dir).unwrap_or_else(|_| kb_dir.to_path_buf());
        return Ok(plan_for_kb_dir(canon_kb_dir, user_cfg, missing_config_err));
    }

    if let Some(lib_toml_path) = find_ancestor_file(&canonical_cwd, ".fes2-library.toml") {
        return Ok(DiscoveryPlan::LocalLibraryToml {
            toml_path: lib_toml_path,
            user_cfg,
            missing_config_err,
        });
    }

    if let Err(err) = std::fs::metadata(canonical_cwd.join("kb.yaml")) {
        if err.kind() == ErrorKind::PermissionDenied {
            return Ok(plan_for_kb_dir(canonical_cwd, user_cfg, missing_config_err));
        }
    }

    if let Some((def_lib, kb_map)) = default_library_containing_kb(&user_cfg, &canonical_cwd) {
        return Ok(DiscoveryPlan::NamedUserLibrary {
            lib_name: def_lib,
            kb_map,
            config_dir: user_cfg.config_dir,
        });
    }

    let kb_subdir = canonical_cwd.join("kb");
    if kb_subdir.join("kb.yaml").is_file() {
        let canon_kb_dir = std::fs::canonicalize(&kb_subdir).unwrap_or(kb_subdir);
        return Ok(plan_for_kb_dir(canon_kb_dir, user_cfg, missing_config_err));
    }

    if explicit_cwd && crate::library::schemaless::dir_contains_kb_markdown_files(&canonical_cwd) {
        return Ok(plan_for_kb_dir(canonical_cwd, user_cfg, missing_config_err));
    }

    if let Some(plan) = resolve_default_library_plan(&user_cfg)? {
        return Ok(plan);
    }

    if let Some(cfg_err) = missing_config_err {
        return Err(cfg_err);
    }

    if crate::library::schemaless::is_code_repo_root(&canonical_cwd) {
        return Err(crate::library::schemaless::code_repo_not_found_error(
            &canonical_cwd,
        ));
    }
    if crate::library::schemaless::dir_contains_kb_markdown_files(&canonical_cwd) {
        return Ok(plan_for_kb_dir(canonical_cwd, user_cfg, missing_config_err));
    }

    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!(
            "no kb.yaml or .fes2-library.toml found at or above '{}'",
            canonical_cwd.display()
        ),
    )
    .with_suggestion(
        "Run 'fes2 init' for a standalone KB, cd into a KB folder, or add a .fes2-library.toml (e.g. `library = \"my-lib\"\\n[kbs]\\nnotes = \"notes\"`).",
    ))
}

fn resolve_default_library_plan(
    user_cfg: &UserConfigToml,
) -> Result<Option<DiscoveryPlan>, FesError> {
    let Some(def_lib) = user_cfg.default_library.as_deref() else {
        return Ok(None);
    };
    let trimmed = def_lib.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if let Some(kb_map) = user_cfg.libraries.get(trimmed).cloned() {
        return Ok(Some(DiscoveryPlan::NamedUserLibrary {
            lib_name: trimmed.to_owned(),
            kb_map,
            config_dir: user_cfg.config_dir.clone(),
        }));
    }
    let configured: Vec<String> = user_cfg.libraries.keys().cloned().collect();
    let cfg_hint = active_config_path_hint();
    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!("configured default_library '{trimmed}' not found in user config [libraries]"),
    )
    .with_did_you_mean(configured)
    .with_suggestion(format!(
        "Update `default_library` in {cfg_hint}, run `fes kb list`, set FES2_LIBRARY, or run inside a KB or .fes2-library.toml directory."
    )))
}

fn plan_for_kb_dir(
    canon_kb_dir: PathBuf,
    user_cfg: UserConfigToml,
    missing_config_err: Option<FesError>,
) -> DiscoveryPlan {
    if let Some(lib_toml_path) = find_ancestor_library_toml_listing_kb(&canon_kb_dir) {
        return DiscoveryPlan::LocalLibraryToml {
            toml_path: lib_toml_path,
            user_cfg,
            missing_config_err,
        };
    }
    if let Some((def_lib, kb_map)) = default_library_containing_kb(&user_cfg, &canon_kb_dir) {
        return DiscoveryPlan::NamedUserLibrary {
            lib_name: def_lib,
            kb_map,
            config_dir: user_cfg.config_dir,
        };
    }
    DiscoveryPlan::StandaloneKb {
        kb_dir: canon_kb_dir,
    }
}

fn default_library_containing_kb(
    user_cfg: &UserConfigToml,
    canon_kb_dir: &Path,
) -> Option<(String, BTreeMap<String, KbPathConfig>)> {
    let def_lib = user_cfg.default_library.as_deref()?;
    let kb_map = user_cfg.libraries.get(def_lib)?;
    let cfg_dir = user_cfg.config_dir.as_deref();
    let listed = kb_map.values().any(|cfg| {
        let joined = resolve_config_kb_path(cfg_dir, cfg.as_path_str());
        std::fs::canonicalize(&joined).is_ok_and(|listed_dir| canon_kb_dir.starts_with(&listed_dir))
    });
    if listed {
        Some((def_lib.to_owned(), kb_map.clone()))
    } else {
        None
    }
}

pub(crate) fn load_standalone_kb(
    kb_dir: &Path,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    match load_kb_handle(None, kb_dir, KbMountOptions::default()) {
        Ok(handle) => {
            let lib_name = format!("local-{}", handle.name());
            let cache_db_path = compute_cache_db_path(&lib_name, kb_dir, cache_dir_override)?;
            let archives = crate::library::archives::resolve_archive_roots_for_kb(
                handle.name(),
                &handle.schema().archives,
                kb_dir,
                false,
            )?;
            let mut kb_archives = BTreeMap::new();
            if !archives.is_empty() {
                kb_archives.insert(handle.name().to_owned(), archives.clone());
            }
            let mut kbs = BTreeMap::new();
            kbs.insert(handle.name().to_owned(), handle);
            Ok(
                LibraryContext::new(lib_name, cache_db_path, kbs, Vec::new())
                    .with_archives(archives)
                    .with_kb_archives(kb_archives),
            )
        }
        Err(err) if err.code == ErrorCode::PermissionDenied => {
            let fallback_name = kb_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(EntryId::slugify)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "default".to_owned());
            let lib_name = format!("local-{fallback_name}");
            let cache_db_path = compute_cache_db_path(&lib_name, kb_dir, cache_dir_override)?;
            Ok(LibraryContext::new(
                lib_name,
                cache_db_path,
                BTreeMap::new(),
                vec![UnreadableKb {
                    kb: fallback_name,
                    path: kb_dir.to_string_lossy().into_owned(),
                    error_code: err.code,
                    reason: err.message,
                }],
            ))
        }
        Err(err) => Err(err),
    }
}

fn find_ancestor_library_toml_listing_kb(canon_kb_dir: &Path) -> Option<PathBuf> {
    let local_toml = canon_kb_dir.join(".fes2-library.toml");
    if local_toml.is_file() {
        return Some(local_toml);
    }
    let mut cur = canon_kb_dir.parent();
    while let Some(dir) = cur {
        let toml_path = dir.join(".fes2-library.toml");
        if toml_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&toml_path) {
                if let Ok(parsed) = toml::from_str::<LocalLibraryToml>(&raw) {
                    let contain_root =
                        std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
                    let listed = parsed.kbs.values().any(|cfg| {
                        let joined = resolve_config_kb_path(Some(&contain_root), cfg.as_path_str());
                        std::fs::canonicalize(&joined)
                            .is_ok_and(|listed_dir| canon_kb_dir.starts_with(&listed_dir))
                    });
                    if listed {
                        return Some(toml_path);
                    }
                }
            }
        }
        cur = dir.parent();
    }
    None
}

pub(crate) fn find_ancestor_file(start: &Path, filename: &str) -> Option<PathBuf> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        let candidate = dir.join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
        cur = dir.parent();
    }
    None
}

fn toml_parent_dir(toml_path: &Path) -> &Path {
    toml_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

pub(crate) fn is_library_toml_trusted(canonical_toml: &Path, user_cfg: &UserConfigToml) -> bool {
    let cfg_dir = user_cfg.config_dir.as_deref();
    user_cfg.trusted_library_files.iter().any(|p| {
        let joined = resolve_config_kb_path(cfg_dir, p);
        let cand = std::fs::canonicalize(&joined).unwrap_or(joined);
        cand == canonical_toml
    })
}

pub(crate) fn parse_local_library_toml(
    toml_path: &Path,
) -> Result<(LocalLibraryToml, PathBuf, PathBuf), FesError> {
    let raw = std::fs::read_to_string(toml_path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", toml_path.display()),
        )
    })?;
    let parsed: LocalLibraryToml = toml::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "invalid .fes2-library.toml '{}': {err}",
                toml_path.display()
            ),
        )
    })?;
    validate_safe_name(".fes2-library.toml 'library'", &parsed.library)?;
    let contain_root = std::fs::canonicalize(toml_parent_dir(toml_path))
        .map_err(|err| FesError::new(ErrorCode::IoError, err.to_string()))?;
    let canonical_toml =
        std::fs::canonicalize(toml_path).unwrap_or_else(|_| toml_path.to_path_buf());
    Ok((parsed, contain_root, canonical_toml))
}

pub(crate) fn load_from_library_toml(
    toml_path: &Path,
    user_cfg: &UserConfigToml,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    let (parsed, contain_root, canonical_toml) = parse_local_library_toml(toml_path)?;
    let is_trusted = is_library_toml_trusted(&canonical_toml, user_cfg);

    let mut kbs = BTreeMap::new();
    let mut unreadable_kbs = Vec::new();
    for (kb_name, loc_cfg) in &parsed.kbs {
        let mount = loc_cfg.resolved_mount_options()?;
        let rel_or_abs = loc_cfg.as_path_str();
        let joined = resolve_config_kb_path(Some(&contain_root), rel_or_abs);
        let resolved = match std::fs::canonicalize(&joined) {
            Ok(p) => p,
            Err(err) => {
                if !is_trusted && !lexically_clean_path(&joined).starts_with(&contain_root) {
                    return Err(trust_violation_error(&canonical_toml, &joined, kb_name));
                }
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::NotFound
                ) {
                    unreadable_kbs.push(UnreadableKb {
                        kb: kb_name.clone(),
                        path: joined.to_string_lossy().into_owned(),
                        error_code: io_kind_to_error_code(err.kind()),
                        reason: format!(
                            "KB '{kb_name}' path '{rel_or_abs}' in '{}' could not be opened: {err}",
                            toml_path.display()
                        ),
                    });
                    continue;
                }
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "KB '{kb_name}' path '{rel_or_abs}' in '{}' does not exist: {err}",
                        toml_path.display()
                    ),
                ));
            }
        };
        if !resolved.starts_with(&contain_root) && !is_trusted {
            return Err(trust_violation_error(&canonical_toml, &resolved, kb_name));
        }
        try_insert_kb_handle(kb_name, &resolved, mount, &mut kbs, &mut unreadable_kbs)?;
    }

    let mut archives = crate::library::archives::resolve_archive_roots_for_toml(
        &parsed.archives,
        &contain_root,
        &canonical_toml,
        is_trusted,
    )?;
    let kb_archives =
        crate::library::archives::merge_kb_archive_roots(&kbs, &mut archives, is_trusted)?;
    let cache_db_path = compute_cache_db_path(&parsed.library, &contain_root, cache_dir_override)?;
    Ok(
        LibraryContext::new(parsed.library, cache_db_path, kbs, unreadable_kbs)
            .with_archives(archives)
            .with_kb_archives(kb_archives),
    )
}

fn collect_toml_library_roots(
    toml_path: &Path,
    user_cfg: &UserConfigToml,
) -> Result<Vec<PathBuf>, FesError> {
    let (parsed, contain_root, canonical_toml) = parse_local_library_toml(toml_path)?;
    let is_trusted = is_library_toml_trusted(&canonical_toml, user_cfg);
    let mut roots = Vec::new();
    for (kb_name, loc_cfg) in &parsed.kbs {
        let joined = resolve_config_kb_path(Some(&contain_root), loc_cfg.as_path_str());
        let Ok(resolved) = std::fs::canonicalize(&joined) else {
            if !is_trusted && !lexically_clean_path(&joined).starts_with(&contain_root) {
                return Err(trust_violation_error(&canonical_toml, &joined, kb_name));
            }
            continue;
        };
        if !resolved.starts_with(&contain_root) && !is_trusted {
            return Err(trust_violation_error(&canonical_toml, &resolved, kb_name));
        }
        if crate::library::schemaless::is_readable_kb_dir(&resolved) {
            roots.push(resolved);
        }
    }
    Ok(roots)
}

fn collect_user_library_roots(
    kb_map: &BTreeMap<String, KbPathConfig>,
    config_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for loc_cfg in kb_map.values() {
        let joined = resolve_config_kb_path(config_dir, loc_cfg.as_path_str());
        if let Ok(resolved) = std::fs::canonicalize(&joined) {
            if crate::library::schemaless::is_readable_kb_dir(&resolved) {
                roots.push(resolved);
            }
        }
    }
    roots
}

fn trust_violation_error(canonical_toml: &Path, resolved: &Path, kb_name: &str) -> FesError {
    let cfg_hint = active_config_path_hint();
    let toml_disp = canonical_toml.display();
    let quoted_toml = shell_single_quote(&canonical_toml.to_string_lossy());
    let quoted_resolved = shell_single_quote(&resolved.to_string_lossy());
    FesError::new(
        ErrorCode::LibraryTrustViolation,
        format!(
            ".fes2-library.toml at '{toml_disp}' references outside path '{}' for KB '{kb_name}'",
            resolved.display()
        ),
    )
    .with_suggestion(format!(
        "Run `fes library trust {quoted_toml}` (updates trusted_library_files in {cfg_hint}), or set `FES2_TRUSTED_LIBRARY_FILES={quoted_toml}` for CI/ephemeral runs, or run from inside {quoted_resolved}."
    ))
}

fn load_named_user_library(
    lib_name: &str,
    kb_map: &BTreeMap<String, KbPathConfig>,
    config_dir: Option<&Path>,
    cache_dir_override: Option<&Path>,
) -> Result<LibraryContext, FesError> {
    validate_safe_name("library name", lib_name)?;
    let mut kbs = BTreeMap::new();
    let mut unreadable_kbs = Vec::new();
    for (kb_name, loc_cfg) in kb_map {
        let mount = loc_cfg.resolved_mount_options()?;
        let path_str = loc_cfg.as_path_str();
        let joined = resolve_config_kb_path(config_dir, path_str);
        let resolved = match std::fs::canonicalize(&joined) {
            Ok(p) => p,
            Err(err)
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::NotFound
                ) =>
            {
                unreadable_kbs.push(UnreadableKb {
                    kb: kb_name.clone(),
                    path: joined.to_string_lossy().into_owned(),
                    error_code: io_kind_to_error_code(err.kind()),
                    reason: format!(
                        "configured KB '{kb_name}' at '{path_str}' could not be opened: {err}"
                    ),
                });
                continue;
            }
            Err(err) => {
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!("configured KB '{kb_name}' at '{path_str}' could not be opened: {err}"),
                ));
            }
        };
        try_insert_kb_handle(kb_name, &resolved, mount, &mut kbs, &mut unreadable_kbs)?;
    }
    let mut archives = BTreeMap::new();
    let kb_archives = crate::library::archives::merge_kb_archive_roots(&kbs, &mut archives, true)?;
    let cache_db_path = compute_cache_db_path(lib_name, Path::new(lib_name), cache_dir_override)?;
    Ok(
        LibraryContext::new(lib_name.to_owned(), cache_db_path, kbs, unreadable_kbs)
            .with_archives(archives)
            .with_kb_archives(kb_archives),
    )
}
