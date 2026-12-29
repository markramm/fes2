//! A directory whose contents may not be read. A `kb.yaml` in it cannot be seen, so it must not be
//! mistaken for a plain subfolder of the KB around it.

use crate::library::cache::resolve_config_kb_path;
use crate::library::discover::{parse_local_library_toml, plan_for_kb_dir, DiscoveryPlan};
use crate::library::{KbPathConfig, UserConfigToml};
use fes2_model::FesError;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// True when permissions hide whether `dir` holds a `kb.yaml`.
pub fn is_locked_dir(dir: &Path) -> bool {
    std::fs::metadata(dir.join("kb.yaml"))
        .is_err_and(|err| err.kind() == ErrorKind::PermissionDenied)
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
