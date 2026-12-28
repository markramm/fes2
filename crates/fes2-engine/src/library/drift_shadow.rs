//! Finds the library configurations that apply to a directory but lose to the active one, for
//! `fes library which` and `fes library diff`.

use crate::library::cache::{default_user_config_path, resolve_config_kb_path};
use crate::library::discover::find_ancestor_file;
use crate::library::drift::{
    canonical_or_self, load_library_toml_def, load_standalone_kb_def, map_kb_configs,
    ResolvedLibraryDef,
};
use crate::library::{KbPathConfig, LocalLibraryToml, UserConfigToml};
use crate::registry::paths::resolve_input_path;
use fes2_model::{ErrorCode, FesError, ShadowedLibraryConfig};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct ShadowedEntry {
    pub(crate) summary: ShadowedLibraryConfig,
    pub(crate) def: Option<ResolvedLibraryDef>,
}

struct ShadowScanCtx<'a> {
    canonical_cwd: &'a Path,
    active: &'a ResolvedLibraryDef,
    active_canon: PathBuf,
    shadow_reason: String,
    seen_paths: BTreeSet<PathBuf>,
    out: Vec<ShadowedEntry>,
}

pub(crate) fn collect_shadowed_configs(
    canonical_cwd: &Path,
    active: &ResolvedLibraryDef,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
    is_explicit_cfg: bool,
) -> Vec<ShadowedEntry> {
    let shadow_reason = match active.source_kind.as_str() {
        "fes2_library_env" => "shadowed by FES2_LIBRARY env var".to_owned(),
        other => format!("shadowed by active {other}"),
    };
    let mut scan = ShadowScanCtx {
        canonical_cwd,
        active,
        active_canon: canonical_or_self(&active.config_path),
        shadow_reason,
        seen_paths: BTreeSet::new(),
        out: Vec::new(),
    };

    collect_ancestor_toml_shadows(&mut scan);
    collect_ancestor_kb_yaml_shadow(&mut scan);
    collect_active_user_config_shadow(&mut scan, user_cfg, cfg_path);
    if is_explicit_cfg {
        collect_default_user_config_shadow(&mut scan, cfg_path);
    }
    scan.out
}

fn collect_ancestor_toml_shadows(scan: &mut ShadowScanCtx<'_>) {
    let mut cur = Some(scan.canonical_cwd);
    while let Some(dir) = cur {
        let cand = dir.join(".fes2-library.toml");
        if cand.is_file() {
            let canon = canonical_or_self(&cand);
            if canon != scan.active_canon && scan.seen_paths.insert(canon.clone()) {
                match load_library_toml_def(&canon, &scan.shadow_reason) {
                    Ok(def) => scan.out.push(ShadowedEntry {
                        summary: ShadowedLibraryConfig {
                            source_kind: "local_library_toml".to_owned(),
                            config_path: canon.to_string_lossy().into_owned(),
                            library_name: Some(def.library_name.clone()),
                            reason: scan.shadow_reason.clone(),
                            kb_count: def.kbs.len(),
                        },
                        def: Some(def),
                    }),
                    Err(err) => scan.out.push(ShadowedEntry {
                        summary: ShadowedLibraryConfig {
                            source_kind: "local_library_toml".to_owned(),
                            config_path: canon.to_string_lossy().into_owned(),
                            library_name: None,
                            reason: format!("{} (unreadable: {})", scan.shadow_reason, err.message),
                            kb_count: 0,
                        },
                        def: None,
                    }),
                }
            }
        }
        cur = dir.parent();
    }
}

fn collect_ancestor_kb_yaml_shadow(scan: &mut ShadowScanCtx<'_>) {
    let Some(kb_yaml) = find_ancestor_file(scan.canonical_cwd, "kb.yaml") else {
        return;
    };
    let canon_yaml = canonical_or_self(&kb_yaml);
    let kb_dir_str = canon_yaml
        .parent()
        .map(|p| canonical_or_self(p).to_string_lossy().into_owned())
        .unwrap_or_default();
    let covered_by_active = scan.active.kbs.iter().any(|k| k.path == kb_dir_str);
    if canon_yaml == scan.active_canon
        || covered_by_active
        || !scan.seen_paths.insert(canon_yaml.clone())
    {
        return;
    }
    if let Ok(def) = load_standalone_kb_def(&canon_yaml, "nearest ancestor kb.yaml (standalone KB)")
    {
        scan.out.push(ShadowedEntry {
            summary: ShadowedLibraryConfig {
                source_kind: "kb_yaml_standalone".to_owned(),
                config_path: canon_yaml.to_string_lossy().into_owned(),
                library_name: Some(def.library_name.clone()),
                reason: scan.shadow_reason.clone(),
                kb_count: def.kbs.len(),
            },
            def: Some(def),
        });
    }
}

fn collect_active_user_config_shadow(
    scan: &mut ShadowScanCtx<'_>,
    user_cfg: &UserConfigToml,
    cfg_path: Option<&Path>,
) {
    let Some(user_cfg_path) = cfg_path.filter(|p| p.is_file()) else {
        return;
    };
    let canon_cfg = canonical_or_self(user_cfg_path);
    let active_is_same_cfg = canon_cfg == scan.active_canon;
    let Some((lib_name, kb_map)) =
        pick_shadowed_user_config_library(user_cfg, scan.active, active_is_same_cfg)
    else {
        return;
    };
    let reason = if active_is_same_cfg {
        "default_library shadowed by FES2_LIBRARY env var".to_owned()
    } else {
        scan.shadow_reason.clone()
    };
    let def = ResolvedLibraryDef {
        library_name: lib_name.clone(),
        source_kind: "default_library_config".to_owned(),
        config_path: canon_cfg.clone(),
        precedence_reason: reason.clone(),
        kbs: map_kb_configs(kb_map, user_cfg.config_dir.as_deref()),
    };
    scan.out.push(ShadowedEntry {
        summary: ShadowedLibraryConfig {
            source_kind: "default_library_config".to_owned(),
            config_path: canon_cfg.to_string_lossy().into_owned(),
            library_name: Some(lib_name),
            reason,
            kb_count: def.kbs.len(),
        },
        def: Some(def),
    });
    scan.seen_paths.insert(canon_cfg);
}

fn collect_default_user_config_shadow(scan: &mut ShadowScanCtx<'_>, cfg_path: Option<&Path>) {
    let Some(default_cfg) = default_user_config_path().filter(|p| p.is_file()) else {
        return;
    };
    let canon_def = canonical_or_self(&default_cfg);
    if canon_def == scan.active_canon
        || cfg_path.map(canonical_or_self).as_ref() == Some(&canon_def)
        || !scan.seen_paths.insert(canon_def.clone())
    {
        return;
    }
    let reason = "shadowed by FES2_CONFIG env var";
    scan.out
        .push(load_shadowed_user_config_entry(&canon_def, reason));
}

fn pick_shadowed_user_config_library<'a>(
    user_cfg: &'a UserConfigToml,
    active: &ResolvedLibraryDef,
    active_is_same_cfg: bool,
) -> Option<(String, &'a BTreeMap<String, KbPathConfig>)> {
    if active_is_same_cfg {
        let def_lib = user_cfg.default_library.as_deref()?.trim();
        if def_lib.is_empty() || def_lib == active.library_name {
            return None;
        }
        return user_cfg
            .libraries
            .get(def_lib)
            .map(|m| (def_lib.to_owned(), m));
    }
    if let Some(def_lib) = user_cfg
        .default_library
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(m) = user_cfg.libraries.get(def_lib) {
            return Some((def_lib.to_owned(), m));
        }
    }
    user_cfg
        .libraries
        .get(&active.library_name)
        .map(|m| (active.library_name.clone(), m))
        .or_else(|| {
            user_cfg
                .libraries
                .iter()
                .next()
                .map(|(k, v)| (k.clone(), v))
        })
}

fn load_shadowed_user_config_entry(config_path: &Path, reason: &str) -> ShadowedEntry {
    match parse_user_config_file(config_path) {
        Ok(cfg) => {
            let picked = cfg
                .default_library
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|name| cfg.libraries.get(name).map(|m| (name.to_owned(), m)))
                .or_else(|| cfg.libraries.iter().next().map(|(k, v)| (k.clone(), v)));
            match picked {
                Some((lib_name, kb_map)) => {
                    let def = ResolvedLibraryDef {
                        library_name: lib_name.clone(),
                        source_kind: "default_user_config".to_owned(),
                        config_path: config_path.to_path_buf(),
                        precedence_reason: reason.to_owned(),
                        kbs: map_kb_configs(kb_map, cfg.config_dir.as_deref()),
                    };
                    ShadowedEntry {
                        summary: ShadowedLibraryConfig {
                            source_kind: "default_user_config".to_owned(),
                            config_path: config_path.to_string_lossy().into_owned(),
                            library_name: Some(lib_name),
                            reason: reason.to_owned(),
                            kb_count: def.kbs.len(),
                        },
                        def: Some(def),
                    }
                }
                None => ShadowedEntry {
                    summary: ShadowedLibraryConfig {
                        source_kind: "default_user_config".to_owned(),
                        config_path: config_path.to_string_lossy().into_owned(),
                        library_name: None,
                        reason: reason.to_owned(),
                        kb_count: 0,
                    },
                    def: None,
                },
            }
        }
        Err(err) => ShadowedEntry {
            summary: ShadowedLibraryConfig {
                source_kind: "default_user_config".to_owned(),
                config_path: config_path.to_string_lossy().into_owned(),
                library_name: None,
                reason: format!("{reason} (unreadable: {})", err.message),
                kb_count: 0,
            },
            def: None,
        },
    }
}

pub(crate) fn parse_user_config_file(path: &Path) -> Result<UserConfigToml, FesError> {
    let raw = std::fs::read_to_string(path).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", path.display()),
        )
    })?;
    let mut cfg = toml::from_str::<UserConfigToml>(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid config '{}': {err}", path.display()),
        )
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    cfg.config_dir = Some(canonical_or_self(parent));
    Ok(cfg)
}

pub(crate) fn load_explicit_other_library(
    cwd: &Path,
    other_path: &Path,
    active: &ResolvedLibraryDef,
) -> Result<ResolvedLibraryDef, FesError> {
    let resolved = resolve_input_path(cwd, other_path);
    let canon = std::fs::canonicalize(&resolved).map_err(|err| {
        let code = if err.kind() == ErrorKind::NotFound {
            ErrorCode::NotFound
        } else {
            ErrorCode::IoError
        };
        FesError::new(
            code,
            format!(
                "competing library config '{}' could not be opened: {err}",
                resolved.display()
            ),
        )
    })?;

    if canon.is_dir() {
        let lib_toml = canon.join(".fes2-library.toml");
        if lib_toml.is_file() {
            return load_library_toml_def(&lib_toml, "explicit --other directory");
        }
        let kb_yaml = canon.join("kb.yaml");
        if kb_yaml.is_file() {
            return load_standalone_kb_def(&kb_yaml, "explicit --other directory");
        }
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!(
                "no .fes2-library.toml or kb.yaml found in '{}'",
                canon.display()
            ),
        ));
    }

    let fname = canon.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if fname == "kb.yaml" {
        return load_standalone_kb_def(&canon, "explicit --other kb.yaml");
    }

    let raw = std::fs::read_to_string(&canon).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading '{}': {err}", canon.display()),
        )
    })?;
    let val: toml::Value = toml::from_str(&raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid TOML in '{}': {err}", canon.display()),
        )
    })?;
    let is_library_toml = fname.ends_with(".fes2-library.toml")
        || (val.get("libraries").is_none()
            && (val.get("library").is_some() || val.get("kbs").is_some()));
    if is_library_toml {
        return load_library_toml_def(&canon, "explicit --other .fes2-library.toml");
    }
    let user_cfg = parse_user_config_file(&canon)?;
    let same_file = canon == canonical_or_self(&active.config_path);
    let (lib_name, kb_map) =
        select_library_from_other_config(&user_cfg, active, same_file, &canon)?;
    Ok(ResolvedLibraryDef {
        library_name: lib_name,
        source_kind: "user_config_toml".to_owned(),
        config_path: canon,
        precedence_reason: "explicit --other config.toml".to_owned(),
        kbs: map_kb_configs(kb_map, user_cfg.config_dir.as_deref()),
    })
}

fn select_library_from_other_config<'a>(
    cfg: &'a UserConfigToml,
    active: &ResolvedLibraryDef,
    same_file: bool,
    path: &Path,
) -> Result<(String, &'a BTreeMap<String, KbPathConfig>), FesError> {
    if let Some(def) = cfg
        .default_library
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !same_file || def != active.library_name {
            if let Some(m) = cfg.libraries.get(def) {
                return Ok((def.to_owned(), m));
            }
        }
    }
    if !same_file {
        if let Some(m) = cfg.libraries.get(&active.library_name) {
            return Ok((active.library_name.clone(), m));
        }
    }
    if cfg.libraries.len() == 1 {
        if let Some((k, v)) = cfg.libraries.iter().next() {
            return Ok((k.clone(), v));
        }
    }
    Err(FesError::new(
        ErrorCode::KbNotFound,
        format!(
            "no comparable library found in '{}' (set default_library or specify a .fes2-library.toml)",
            path.display()
        ),
    )
    .with_did_you_mean(cfg.libraries.keys().cloned().collect()))
}

pub(crate) fn find_ancestor_library_toml_listing_dir(canon_dir: &Path) -> Option<PathBuf> {
    let local_toml = canon_dir.join(".fes2-library.toml");
    if local_toml.is_file() {
        return Some(local_toml);
    }
    let mut cur = canon_dir.parent();
    while let Some(dir) = cur {
        let toml_path = dir.join(".fes2-library.toml");
        if toml_path.is_file() {
            if let Ok(raw) = std::fs::read_to_string(&toml_path) {
                if let Ok(parsed) = toml::from_str::<LocalLibraryToml>(&raw) {
                    let contain_root = canonical_or_self(dir);
                    let listed = parsed.kbs.values().any(|cfg| {
                        let joined = resolve_config_kb_path(Some(&contain_root), cfg.as_path_str());
                        std::fs::canonicalize(&joined)
                            .is_ok_and(|listed_dir| canon_dir.starts_with(&listed_dir))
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
