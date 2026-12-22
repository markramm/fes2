//! Says where a lease is recorded, and warns when that is narrower than the KB's Git sharing.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_queue_durable::active_claim_meta_holder;
use fes2_index::IndexedDurableClaim;
use fes2_model::{Capability, LeaseOutcome, LeaseRecord, LeaseScope};
use std::collections::{BTreeSet, HashMap};
use std::io::Read as _;
use std::path::{Path, PathBuf};

const MAX_GIT_CONFIG_BYTES: u64 = 256 * 1024;

/// Sets `scope` from the KB's files: durable when an unexpired claim record names the same worker.
pub(crate) fn with_lease_scope(handle: &KbHandle, mut lease: LeaseRecord) -> LeaseRecord {
    let on_disk = active_claim_meta_holder(handle, &lease.id);
    if on_disk.as_deref() == Some(lease.worker_id.as_str()) {
        lease.scope = LeaseScope::Durable;
    }
    lease
}

/// Sets every lease's `scope` from the indexed claim records, without reading the KB's files.
pub(crate) fn set_indexed_lease_scopes(
    leases: &mut [LeaseRecord],
    claims: &HashMap<(String, String), IndexedDurableClaim>,
) {
    for lease in leases {
        let claim = claims.get(&(lease.kb.clone(), lease.id.clone()));
        if claim.is_some_and(|c| c.is_held_by(&lease.worker_id)) {
            lease.scope = LeaseScope::Durable;
        }
    }
}

/// Builds a lease reply without warnings, setting the lease's scope.
pub(crate) fn lease_outcome(
    scoped: &ScopedLibrary<'_>,
    handle: &KbHandle,
    id: String,
    action: impl Into<String>,
    lease: Option<LeaseRecord>,
) -> LeaseOutcome {
    LeaseOutcome {
        library: scoped.library_name().to_owned(),
        kb: handle.name().to_owned(),
        id,
        action: action.into(),
        lease: lease.map(|l| with_lease_scope(handle, l)),
        warnings: Vec::new(),
    }
}

/// Returns at most one warning, naming the KBs that have a Git remote and a lease in `leases` that
/// only this machine can see.
pub(crate) fn local_lease_warnings<'a>(
    scoped: &ScopedLibrary<'_>,
    leases: impl IntoIterator<Item = &'a LeaseRecord>,
) -> Vec<String> {
    let kbs: BTreeSet<&str> = leases
        .into_iter()
        .filter(|l| l.scope == LeaseScope::LocalCache)
        .map(|l| l.kb.as_str())
        .collect();
    let shared: Vec<&str> = kbs
        .into_iter()
        .filter(|kb| {
            scoped
                .resolve_kb_for(Some(kb), Capability::Read)
                .is_ok_and(|h| dir_has_git_remote(h.root_dir()))
        })
        .collect();
    if shared.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "KB '{}' has a Git remote, but other machines cannot see a lease in the local cache and can claim the same entry. \
         `--durable` (`durable` over MCP and HTTP) or `write_through: true` records claims in the KB's files; \
         other machines see those only after a push and pull.",
        shared.join("', '")
    )]
}

/// Fast `<0.1ms` pure-filesystem check for whether `start_dir` sits inside a Git repository
/// that configures at least one `[remote "..."]` section (supports standard `.git/` and worktrees).
pub fn dir_has_git_remote(start_dir: &Path) -> bool {
    let start = std::fs::canonicalize(start_dir).unwrap_or_else(|_| start_dir.to_path_buf());
    let Some(git_dir) = find_git_dir(&start) else {
        return false;
    };
    let config_path = resolve_git_config_path(&git_dir);
    let Ok(file) = std::fs::File::open(config_path) else {
        return false;
    };
    let mut raw = String::new();
    if file
        .take(MAX_GIT_CONFIG_BYTES)
        .read_to_string(&mut raw)
        .is_err()
    {
        return false;
    }
    raw.lines()
        .map(str::trim)
        .any(|line| line.starts_with("[remote \"") && line.contains("\"]"))
}

fn find_git_dir(start_dir: &Path) -> Option<PathBuf> {
    let mut cur = start_dir;
    loop {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dot_git) {
                if let Some(raw_target) = content
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("gitdir:"))
                {
                    let target = PathBuf::from(raw_target.trim());
                    return Some(if target.is_absolute() {
                        target
                    } else {
                        cur.join(target)
                    });
                }
            }
            return None;
        }
        cur = cur.parent()?;
    }
}

fn resolve_git_config_path(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = std::fs::read_to_string(&commondir_file) {
        let rel = raw.trim();
        if !rel.is_empty() {
            let common = Path::new(rel);
            let resolved = if common.is_absolute() {
                common.to_path_buf()
            } else {
                git_dir.join(common)
            };
            let common_cfg = resolved.join("config");
            if common_cfg.is_file() {
                return common_cfg;
            }
        }
    }
    git_dir.join("config")
}
