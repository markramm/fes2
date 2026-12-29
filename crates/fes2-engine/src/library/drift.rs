//! `fes library which` and `fes library diff`: report which library configuration is active for
//! a directory and why, and how it differs from another configuration.

use crate::library::cache::{
    active_config_path_hint, env_non_empty, load_user_config, resolve_config_kb_path,
    resolve_user_config_path,
};
use crate::library::discover::find_ancestor_file;
use crate::library::drift_shadow::{
    collect_shadowed_configs, find_ancestor_library_toml_listing_dir, load_explicit_other_library,
};
use crate::library::locked::{hides_kb_yaml, hides_notes, is_locked_dir, names_only_itself};
use crate::library::{KbPathConfig, LocalLibraryToml, UserConfigToml};
use fes2_model::{
    ErrorCode, FesError, KbSchema, LibraryDiffOutcome, LibraryKbDrift, LibraryKbInfo,
    LibraryWhichOutcome,
};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

const LOCKED_KB_SUBDIR: &str = "unreadable directory ./kb (standalone KB)";

#[derive(Debug, Clone)]
pub(crate) struct ResolvedLibraryDef {
    pub(crate) library_name: String,
    pub(crate) source_kind: String,
    pub(crate) config_path: PathBuf,
    pub(crate) precedence_reason: String,
    pub(crate) kbs: Vec<LibraryKbInfo>,
}

/// Resolves the active library for `cwd` and reports its source, precedence reason, KBs, and
/// every competing/shadowed library configuration discovered.
pub fn library_which(cwd: &Path, explicit_cwd: bool) -> Result<LibraryWhichOutcome, FesError> {
    let canonical_cwd = canonical_or_self(cwd);
    let (user_cfg, cfg_path, is_explicit_cfg, missing_cfg_err) = load_user_config_with_path()?;
    let active = resolve_active_library(
        &canonical_cwd,
        explicit_cwd,
        &user_cfg,
        cfg_path.as_deref(),
        missing_cfg_err,
    )?;
    let shadowed = collect_shadowed_configs(
        &canonical_cwd,
        &active,
        &user_cfg,
        cfg_path.as_deref(),
        is_explicit_cfg,
    );
    Ok(LibraryWhichOutcome {
        library_name: active.library_name,
        source_kind: active.source_kind,
        active_config_path: active.config_path.to_string_lossy().into_owned(),
        precedence_reason: active.precedence_reason,
        kbs: active.kbs,
        shadowed_configs: shadowed.into_iter().map(|s| s.summary).collect(),
    })
}

/// Compares the active library definition against `other` (or the highest-priority shadowed
/// library config when `other` is `None`).
pub fn library_diff(
    cwd: &Path,
    explicit_cwd: bool,
    other: Option<&Path>,
) -> Result<LibraryDiffOutcome, FesError> {
    let canonical_cwd = canonical_or_self(cwd);
    let (user_cfg, cfg_path, is_explicit_cfg, missing_cfg_err) = load_user_config_with_path()?;
    let active = resolve_active_library(
        &canonical_cwd,
        explicit_cwd,
        &user_cfg,
        cfg_path.as_deref(),
        missing_cfg_err,
    )?;

    let other_def = match other {
        Some(path) => Some(load_explicit_other_library(cwd, path, &active)?),
        None => {
            let shadowed = collect_shadowed_configs(
                &canonical_cwd,
                &active,
                &user_cfg,
                cfg_path.as_deref(),
                is_explicit_cfg,
            );
            shadowed.into_iter().find_map(|s| s.def)
        }
    };

    let Some(other_def) = other_def else {
        return Ok(LibraryDiffOutcome {
            active_library: active.library_name,
            active_source_kind: active.source_kind,
            active_config_path: active.config_path.to_string_lossy().into_owned(),
            other_library: None,
            other_source_kind: None,
            other_config_path: None,
            has_competing_config: false,
            has_drift: false,
            status: "no_competing_config".to_owned(),
            only_in_active: Vec::new(),
            only_in_other: Vec::new(),
            drifted: Vec::new(),
            matching_count: active.kbs.len(),
        });
    };

    Ok(build_diff_outcome(&active, &other_def))
}

pub(crate) fn canonical_or_self(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let cleaned = lexically_clean_path(path);
    let mut suffix_parts = Vec::new();
    let mut cur = cleaned.as_path();
    while let Some(name) = cur.file_name() {
        suffix_parts.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break;
        };
        if !parent.as_os_str().is_empty() {
            if let Ok(mut base) = std::fs::canonicalize(parent) {
                for seg in suffix_parts.into_iter().rev() {
                    base.push(seg);
                }
                return base;
            }
        }
        cur = parent;
    }
    cleaned
}

fn lexically_clean_path(path: &Path) -> PathBuf {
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
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn load_user_config_with_path(
) -> Result<(UserConfigToml, Option<PathBuf>, bool, Option<FesError>), FesError> {
    let (cfg_path, is_explicit) = match resolve_user_config_path() {
        Some((p, explicit)) => (Some(canonical_or_self(&p)), explicit),
        None => (None, false),
    };
    match load_user_config() {
        Ok(cfg) => Ok((cfg, cfg_path, is_explicit, None)),
        Err(err) if err.code == ErrorCode::KbNotFound => {
            Ok((UserConfigToml::default(), cfg_path, is_explicit, Some(err)))
        }
        Err(err) => Err(err),
    }
}

/// Resolves the library named by `FES2_LIBRARY`, which must exist in the user config.
fn library_from_env(
    env_lib: String,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
    missing_cfg_err: Option<FesError>,
) -> Result<ResolvedLibraryDef, FesError> {
    if let Some(kb_map) = user_cfg.libraries.get(&env_lib) {
        let config_path = cfg_path
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(active_config_path_hint()));
        return Ok(ResolvedLibraryDef {
            library_name: env_lib,
            source_kind: "fes2_library_env".to_owned(),
            config_path,
            precedence_reason: "FES2_LIBRARY env var".to_owned(),
            kbs: map_kb_configs(kb_map, user_cfg.config_dir.as_deref()),
        });
    }
    if let Some(err) = missing_cfg_err {
        return Err(err);
    }
    let configured: Vec<String> = user_cfg.libraries.keys().cloned().collect();
    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!("library '{env_lib}' (from FES2_LIBRARY) not found in user config"),
    )
    .with_did_you_mean(configured))
}

fn resolve_active_library(
    canonical_cwd: &Path,
    explicit_cwd: bool,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
    missing_cfg_err: Option<FesError>,
) -> Result<ResolvedLibraryDef, FesError> {
    if let Some(env_lib) = env_non_empty("FES2_LIBRARY") {
        return library_from_env(env_lib, user_cfg, cfg_path, missing_cfg_err);
    }

    if is_locked_dir(canonical_cwd) {
        let reason = "unreadable directory (standalone KB)";
        return resolve_for_locked_dir(canonical_cwd, user_cfg, cfg_path, reason);
    }

    if let Some(kb_yaml_path) = find_ancestor_file(canonical_cwd, "kb.yaml") {
        let kb_dir = kb_yaml_path.parent().unwrap_or(canonical_cwd);
        let canon_kb_dir = canonical_or_self(kb_dir);
        return resolve_for_kb_dir(
            &canon_kb_dir,
            user_cfg,
            cfg_path,
            false,
            "nearest ancestor kb.yaml (standalone KB)",
        );
    }

    if let Some(lib_toml_path) = find_ancestor_file(canonical_cwd, ".fes2-library.toml") {
        return load_library_toml_def(&lib_toml_path, "nearest ancestor .fes2-library.toml");
    }

    if let Some((def_lib, kb_map)) = default_library_containing_dir(user_cfg, canonical_cwd) {
        return Ok(user_library_def(
            def_lib,
            kb_map,
            user_cfg.config_dir.as_deref(),
            cfg_path,
            "default_library in config.toml containing current directory",
        ));
    }

    let kb_subdir = canonical_cwd.join("kb");
    if hides_kb_yaml(&kb_subdir) {
        return resolve_for_locked_dir(&kb_subdir, user_cfg, cfg_path, LOCKED_KB_SUBDIR);
    }
    if kb_subdir.join("kb.yaml").is_file() {
        let canon_kb_dir = canonical_or_self(&kb_subdir);
        return resolve_for_kb_dir(
            &canon_kb_dir,
            user_cfg,
            cfg_path,
            false,
            "./kb/kb.yaml (standalone KB)",
        );
    }

    if explicit_cwd && crate::library::schemaless::dir_contains_kb_markdown_files(canonical_cwd) {
        return resolve_for_kb_dir(
            canonical_cwd,
            user_cfg,
            cfg_path,
            true,
            "schemaless KB directory with Markdown files",
        );
    }
    if explicit_cwd && hides_notes(&kb_subdir) {
        return resolve_for_locked_dir(&kb_subdir, user_cfg, cfg_path, LOCKED_KB_SUBDIR);
    }

    if let Some(def_lib) = user_cfg
        .default_library
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(kb_map) = user_cfg.libraries.get(def_lib) {
            return Ok(user_library_def(
                def_lib.to_owned(),
                kb_map,
                user_cfg.config_dir.as_deref(),
                cfg_path,
                "fallback to default_library in config.toml",
            ));
        }
        return Err(FesError::new(
            ErrorCode::KbNotFound,
            format!("configured default_library '{def_lib}' not found in user config [libraries]"),
        )
        .with_did_you_mean(user_cfg.libraries.keys().cloned().collect()));
    }

    if let Some(err) = missing_cfg_err {
        return Err(err);
    }

    if !crate::library::schemaless::is_code_repo_root(canonical_cwd)
        && crate::library::schemaless::dir_contains_kb_markdown_files(canonical_cwd)
    {
        return resolve_for_kb_dir(
            canonical_cwd,
            user_cfg,
            cfg_path,
            true,
            "schemaless KB directory with Markdown files",
        );
    }

    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!(
            "no kb.yaml or .fes2-library.toml found at or above '{}'",
            canonical_cwd.display()
        ),
    ))
}

/// The counterpart of `plan_for_locked_dir`.
fn resolve_for_locked_dir(
    dir: &Path,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
    reason: &str,
) -> Result<ResolvedLibraryDef, FesError> {
    let dir = canonical_or_self(dir);
    // A library file that cannot be used is passed over there too.
    if let Ok(def) = resolve_for_kb_dir(&dir, user_cfg, cfg_path, false, reason) {
        let roots: Vec<PathBuf> = def.kbs.iter().map(|kb| PathBuf::from(&kb.path)).collect();
        if names_only_itself(&roots, &dir) {
            return Ok(def);
        }
    }
    load_standalone_kb_def(&dir.join("kb.yaml"), reason)
}

fn resolve_for_kb_dir(
    canon_kb_dir: &Path,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
    is_schemaless: bool,
    standalone_reason: &str,
) -> Result<ResolvedLibraryDef, FesError> {
    if let Some(lib_toml) = find_ancestor_library_toml_listing_dir(canon_kb_dir) {
        return load_library_toml_def(&lib_toml, "nearest ancestor .fes2-library.toml listing KB");
    }
    if let Some((def_lib, kb_map)) = default_library_containing_dir(user_cfg, canon_kb_dir) {
        return Ok(user_library_def(
            def_lib,
            kb_map,
            user_cfg.config_dir.as_deref(),
            cfg_path,
            "default_library in config.toml containing current KB",
        ));
    }
    if is_schemaless {
        let kb_name = crate::library::schemaless::derive_kb_name_from_dir(canon_kb_dir);
        return Ok(ResolvedLibraryDef {
            library_name: format!("local-{kb_name}"),
            source_kind: "schemaless_cwd".to_owned(),
            config_path: canon_kb_dir.to_path_buf(),
            precedence_reason: "schemaless KB directory with Markdown files".to_owned(),
            kbs: vec![LibraryKbInfo {
                kb: kb_name,
                path: canon_kb_dir.to_string_lossy().into_owned(),
                read_only: false,
                exists: canon_kb_dir.is_dir(),
            }],
        });
    }
    load_standalone_kb_def(&canon_kb_dir.join("kb.yaml"), standalone_reason)
}

fn user_library_def(
    lib_name: String,
    kb_map: &BTreeMap<String, KbPathConfig>,
    config_dir: Option<&Path>,
    cfg_path: Option<&Path>,
    reason: &str,
) -> ResolvedLibraryDef {
    let config_path = cfg_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(active_config_path_hint()));
    ResolvedLibraryDef {
        library_name: lib_name,
        source_kind: "default_library_config".to_owned(),
        config_path,
        precedence_reason: reason.to_owned(),
        kbs: map_kb_configs(kb_map, config_dir),
    }
}

fn kb_yaml_read_only(kb_dir: &Path) -> bool {
    let yaml_path = kb_dir.join("kb.yaml");
    let Ok(raw) = std::fs::read_to_string(&yaml_path) else {
        return false;
    };
    KbSchema::parse_yaml(&raw).is_ok_and(|schema| schema.read_only)
}

pub(crate) fn map_kb_configs(
    kb_map: &BTreeMap<String, KbPathConfig>,
    base_dir: Option<&Path>,
) -> Vec<LibraryKbInfo> {
    kb_map
        .iter()
        .map(|(kb_name, cfg)| {
            let joined = resolve_config_kb_path(base_dir, cfg.as_path_str());
            let resolved = canonical_or_self(&joined);
            let exists = resolved.join("kb.yaml").is_file() || resolved.is_dir();
            let effective_read_only = cfg.is_mount_read_only() || kb_yaml_read_only(&resolved);
            LibraryKbInfo {
                kb: kb_name.clone(),
                path: resolved.to_string_lossy().into_owned(),
                read_only: effective_read_only,
                exists,
            }
        })
        .collect()
}

pub(crate) fn load_library_toml_def(
    toml_path: &Path,
    reason: &str,
) -> Result<ResolvedLibraryDef, FesError> {
    let canon_toml = canonical_or_self(toml_path);
    let raw = std::fs::read_to_string(&canon_toml).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", canon_toml.display()),
        )
    })?;
    let parsed: LocalLibraryToml = toml::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "invalid .fes2-library.toml '{}': {err}",
                canon_toml.display()
            ),
        )
    })?;
    let base_dir = canon_toml
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(canonical_or_self);
    Ok(ResolvedLibraryDef {
        library_name: parsed.library,
        source_kind: "local_library_toml".to_owned(),
        config_path: canon_toml,
        precedence_reason: reason.to_owned(),
        kbs: map_kb_configs(&parsed.kbs, base_dir.as_deref()),
    })
}

pub(crate) fn load_standalone_kb_def(
    kb_yaml_path: &Path,
    precedence_reason: &str,
) -> Result<ResolvedLibraryDef, FesError> {
    let canon_yaml = canonical_or_self(kb_yaml_path);
    let kb_dir = canon_yaml
        .parent()
        .map(canonical_or_self)
        .unwrap_or_else(|| PathBuf::from("."));
    let (kb_name, read_only) = match std::fs::read_to_string(&canon_yaml) {
        Ok(raw) => match KbSchema::parse_yaml(&raw) {
            Ok(schema) => {
                let name = if schema.name.is_empty() {
                    crate::library::schemaless::derive_kb_name_from_dir(&kb_dir)
                } else {
                    schema.name
                };
                (name, schema.read_only)
            }
            Err(_) => (
                crate::library::schemaless::derive_kb_name_from_dir(&kb_dir),
                false,
            ),
        },
        Err(_) => (
            crate::library::schemaless::derive_kb_name_from_dir(&kb_dir),
            false,
        ),
    };
    Ok(ResolvedLibraryDef {
        library_name: format!("local-{kb_name}"),
        source_kind: "kb_yaml_standalone".to_owned(),
        config_path: canon_yaml,
        precedence_reason: precedence_reason.to_owned(),
        kbs: vec![LibraryKbInfo {
            kb: kb_name,
            path: kb_dir.to_string_lossy().into_owned(),
            read_only,
            exists: kb_dir.is_dir(),
        }],
    })
}

fn default_library_containing_dir<'a>(
    user_cfg: &'a UserConfigToml,
    canon_dir: &Path,
) -> Option<(String, &'a BTreeMap<String, KbPathConfig>)> {
    let def_lib = user_cfg.default_library.as_deref()?;
    let kb_map = user_cfg.libraries.get(def_lib)?;
    let cfg_dir = user_cfg.config_dir.as_deref();
    let listed = kb_map.values().any(|cfg| {
        let joined = resolve_config_kb_path(cfg_dir, cfg.as_path_str());
        std::fs::canonicalize(&joined).is_ok_and(|listed_dir| canon_dir.starts_with(&listed_dir))
    });
    listed.then(|| (def_lib.to_owned(), kb_map))
}

fn build_diff_outcome(
    active: &ResolvedLibraryDef,
    other: &ResolvedLibraryDef,
) -> LibraryDiffOutcome {
    let active_map: BTreeMap<&str, &LibraryKbInfo> =
        active.kbs.iter().map(|k| (k.kb.as_str(), k)).collect();
    let other_map: BTreeMap<&str, &LibraryKbInfo> =
        other.kbs.iter().map(|k| (k.kb.as_str(), k)).collect();

    let mut only_in_active = Vec::new();
    let mut only_in_other = Vec::new();
    let mut drifted = Vec::new();
    let mut matching_count = 0usize;

    for (name, a_kb) in &active_map {
        match other_map.get(name) {
            None => only_in_active.push((*a_kb).clone()),
            Some(o_kb) => {
                let path_differs = a_kb.path != o_kb.path;
                let read_only_differs = a_kb.read_only != o_kb.read_only;
                if path_differs || read_only_differs {
                    drifted.push(LibraryKbDrift {
                        kb: (*name).to_owned(),
                        active_path: a_kb.path.clone(),
                        other_path: o_kb.path.clone(),
                        path_differs,
                        active_read_only: a_kb.read_only,
                        other_read_only: o_kb.read_only,
                        read_only_differs,
                    });
                } else {
                    matching_count += 1;
                }
            }
        }
    }
    for (name, o_kb) in &other_map {
        if !active_map.contains_key(name) {
            only_in_other.push((*o_kb).clone());
        }
    }

    let has_drift = !only_in_active.is_empty() || !only_in_other.is_empty() || !drifted.is_empty();
    let status = if has_drift {
        "drift_detected"
    } else {
        "no_drift"
    };

    LibraryDiffOutcome {
        active_library: active.library_name.clone(),
        active_source_kind: active.source_kind.clone(),
        active_config_path: active.config_path.to_string_lossy().into_owned(),
        other_library: Some(other.library_name.clone()),
        other_source_kind: Some(other.source_kind.clone()),
        other_config_path: Some(other.config_path.to_string_lossy().into_owned()),
        has_competing_config: true,
        has_drift,
        status: status.to_owned(),
        only_in_active,
        only_in_other,
        drifted,
        matching_count,
    }
}
