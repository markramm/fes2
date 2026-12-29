//! A directory whose contents may not be read. A `kb.yaml` in it cannot be seen, so it must not be
//! mistaken for a plain subfolder of the KB around it, nor a locked `kb` subfolder for no KB.

use crate::library::cache::resolve_config_kb_path;
use crate::library::discover::{
    collect_toml_library_roots, collect_user_library_roots, parse_local_library_toml,
    plan_for_kb_dir, resolve_discovery_plan_for_library, DiscoveryPlan,
};
use crate::library::{KbPathConfig, UserConfigToml};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Resolves `(named_library, sorted_canonical_kb_roots)` for a caller's `cwd`, `explicit_cwd`,
/// and `library_override` without reading `FES2_LIBRARY` from the daemon's own process env.
pub fn discover_library_identity(
    cwd: &Path,
    explicit_cwd: bool,
    library_override: Option<&str>,
) -> Result<(Option<String>, Vec<PathBuf>), FesError> {
    let override_owned = library_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let (name, mut roots) =
        match resolve_discovery_plan_for_library(cwd, explicit_cwd, override_owned)? {
            DiscoveryPlan::NamedUserLibrary {
                lib_name,
                kb_map,
                config_dir,
            } => (
                Some(lib_name),
                collect_user_library_roots(&kb_map, config_dir.as_deref()),
            ),
            DiscoveryPlan::LocalLibraryToml {
                toml_path,
                user_cfg,
                missing_config_err,
            } => {
                let roots = match collect_toml_library_roots(&toml_path, &user_cfg) {
                    Ok(list) => list,
                    Err(err) if err.code == ErrorCode::LibraryTrustViolation => {
                        return Err(missing_config_err.unwrap_or(err));
                    }
                    Err(err) => return Err(err),
                };
                let lib_name = parse_local_library_toml(&toml_path)
                    .ok()
                    .map(|(parsed, _, _)| parsed.library);
                (lib_name, roots)
            }
            DiscoveryPlan::StandaloneKb { kb_dir } => {
                let canon = std::fs::canonicalize(&kb_dir).unwrap_or(kb_dir);
                let roots = if crate::library::schemaless::is_readable_kb_dir(&canon) {
                    vec![canon]
                } else {
                    Vec::new()
                };
                (None, roots)
            }
        };
    roots.sort();
    roots.dedup();
    Ok((name, roots))
}

/// True when permissions hide whether `dir` holds a `kb.yaml`.
pub fn is_locked_dir(dir: &Path) -> bool {
    std::fs::metadata(dir.join("kb.yaml"))
        .is_err_and(|err| err.kind() == ErrorKind::PermissionDenied)
}

/// True when a `kb` subfolder may hold a `kb.yaml` that permissions hide. One that can still be
/// listed shows whether it does.
pub(crate) fn hides_kb_yaml(kb_subdir: &Path) -> bool {
    let seen_absent = || {
        std::fs::read_dir(kb_subdir).is_ok_and(|mut names| {
            names.all(|entry| entry.is_ok_and(|e| !e.file_name().eq_ignore_ascii_case("kb.yaml")))
        })
    };
    is_locked_dir(kb_subdir) && !seen_absent()
}

/// True when permissions hide the notes a `kb` subfolder may hold, whether or not it has a
/// `kb.yaml`. Notes alone make a directory named with `-C` a KB.
pub(crate) fn hides_notes(kb_subdir: &Path) -> bool {
    is_locked_dir(kb_subdir)
        || std::fs::read_dir(kb_subdir).is_err_and(|err| err.kind() == ErrorKind::PermissionDenied)
}

/// True when `roots` has `dir` itself and no KB that contains it.
pub(crate) fn names_only_itself(roots: &[PathBuf], dir: &Path) -> bool {
    roots.iter().any(|root| root == dir)
        && !roots
            .iter()
            .any(|root| root != dir && dir.starts_with(root))
}

/// The library that lists a locked `dir`, or `dir` alone. A library that also lists a KB around it
/// is not used, since a command would then read or write that KB instead.
pub(crate) fn plan_for_locked_dir(
    dir: PathBuf,
    user_cfg: UserConfigToml,
    missing_config_err: Option<FesError>,
) -> DiscoveryPlan {
    let plan = plan_for_kb_dir(dir.clone(), user_cfg, missing_config_err);
    let roots = match &plan {
        DiscoveryPlan::NamedUserLibrary {
            kb_map, config_dir, ..
        } => canonical_roots(kb_map, config_dir.as_deref()),
        DiscoveryPlan::LocalLibraryToml { toml_path, .. } => parse_local_library_toml(toml_path)
            .map(|(parsed, base_dir, _)| canonical_roots(&parsed.kbs, Some(&base_dir)))
            .unwrap_or_default(),
        DiscoveryPlan::StandaloneKb { .. } => return plan,
    };
    if names_only_itself(&roots, &dir) {
        plan
    } else {
        DiscoveryPlan::StandaloneKb { kb_dir: dir }
    }
}

fn canonical_roots(
    kb_map: &BTreeMap<String, KbPathConfig>,
    base_dir: Option<&Path>,
) -> Vec<PathBuf> {
    kb_map
        .values()
        .filter_map(|cfg| {
            std::fs::canonicalize(resolve_config_kb_path(base_dir, cfg.as_path_str())).ok()
        })
        .collect()
}
