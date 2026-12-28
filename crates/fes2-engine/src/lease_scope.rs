//! Says where a lease is recorded, and warns when that is narrower than the KB's Git sharing.

use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::queue::durable::active_claim_meta_holder;
use chrono::{DateTime, Utc};
use fes2_index::IndexedDurableClaim;
use fes2_model::{
    parse_meta_jsonl_bytes_tolerant, Capability, EntryId, EntryKey, LeaseOutcome, LeaseRecord,
    LeaseScope,
};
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
    claims: &HashMap<EntryKey, IndexedDurableClaim>,
) {
    for lease in leases {
        let claim = claims.get(&EntryKey::new(lease.kb.clone(), lease.id.clone()));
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
    let Some((_, git_dir)) = find_git_dir_and_root(&start) else {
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

/// Derives a repository-shared lease key input when `root_dir` sits inside a Git repository or
/// linked worktree: `git-common-dir:<canonical common git dir>\0<kb path relative to worktree root>`.
///
/// Two worktrees of the same repository share the same common Git directory and relative KB path,
/// so they contend on the same local lease row in `<cache_dir>/leases.db`.
pub(crate) fn git_worktree_lease_key_input(root_dir: &Path) -> Option<String> {
    let canonical = std::fs::canonicalize(root_dir).ok()?;
    let (worktree_root, git_dir) = find_git_dir_and_root(&canonical)?;
    let common_dir = resolve_git_common_dir(&git_dir);
    let canonical_common = std::fs::canonicalize(&common_dir).unwrap_or(common_dir);
    let rel_kb_path = canonical.strip_prefix(&worktree_root).ok()?;
    // For standard repos (where common_dir is `<main_repo>/.git`), resolve to
    // `<main_repo>/<rel_kb_path>` so the main worktree, every linked worktree,
    // and a directory that initializes `.git` later all share the exact same key.
    if canonical_common.file_name().and_then(|n| n.to_str()) == Some(".git") {
        if let Some(main_root) = canonical_common.parent() {
            let shared_path = if rel_kb_path.as_os_str().is_empty() {
                main_root.to_path_buf()
            } else {
                main_root.join(rel_kb_path)
            };
            return Some(shared_path.to_string_lossy().into_owned());
        }
    }
    Some(format!(
        "git-common-dir:{}\0{}",
        canonical_common.to_string_lossy(),
        rel_kb_path.to_string_lossy()
    ))
}

/// The same KB's directory in every other checkout (main or linked worktree) of its repository.
fn other_worktree_kb_roots(root_dir: &Path) -> Vec<PathBuf> {
    let Ok(canonical) = std::fs::canonicalize(root_dir) else {
        return Vec::new();
    };
    let Some((worktree_root, git_dir)) = find_git_dir_and_root(&canonical) else {
        return Vec::new();
    };
    let common = resolve_git_common_dir(&git_dir);
    let common = std::fs::canonicalize(&common).unwrap_or(common);
    let Ok(rel_kb_path) = canonical.strip_prefix(&worktree_root) else {
        return Vec::new();
    };
    let mut checkouts = Vec::new();
    if common.file_name().is_some_and(|n| n == ".git") {
        checkouts.extend(common.parent().map(Path::to_path_buf));
    }
    for item in std::fs::read_dir(common.join("worktrees"))
        .into_iter()
        .flatten()
        .flatten()
    {
        // `gitdir` names the checkout's `.git` file, relative to this directory when not absolute.
        if let Ok(raw) = std::fs::read_to_string(item.path().join("gitdir")) {
            let dot_git = item.path().join(raw.trim());
            checkouts.extend(dot_git.parent().map(Path::to_path_buf));
        }
    }
    let roots: BTreeSet<PathBuf> = checkouts
        .into_iter()
        .filter_map(|c| std::fs::canonicalize(c.join(rel_kb_path)).ok())
        .filter(|root| *root != canonical)
        .collect();
    roots.into_iter().collect()
}

/// Whether `worker` holds an unexpired claim on `id` in another checkout's copy of the KB files.
pub(crate) fn claimed_in_other_worktree(handle: &KbHandle, id: &str, worker: &str) -> bool {
    other_worktree_kb_roots(handle.root_dir())
        .into_iter()
        .any(|root| active_claim_meta_holder(&handle.at_root(root), id).as_deref() == Some(worker))
}

/// When a lease holder last wrote something, in any checkout of the KB's repository: an edit to the
/// entry file, or a `.kb/meta/` record by `worker`. Heartbeats write neither.
pub fn lease_last_activity(
    kb_root: &Path,
    rel_path: &str,
    id: &str,
    worker: &str,
) -> Option<DateTime<Utc>> {
    let meta_name = EntryId::parse_lenient(id).ok()?.encoded_meta_filename();
    let mut roots = other_worktree_kb_roots(kb_root);
    roots.push(kb_root.to_path_buf());
    let mut latest = None;
    for root in roots {
        let edited = std::fs::metadata(root.join(rel_path))
            .and_then(|md| md.modified())
            .ok()
            .map(DateTime::<Utc>::from);
        let ledger = crate::undo_log::read_regular_file_nofollow(
            &root.join(".kb").join("meta").join(&meta_name),
        )
        .map(|bytes| parse_meta_jsonl_bytes_tolerant(&bytes))
        .unwrap_or_default();
        let recorded = ledger
            .active_records
            .iter()
            .filter(|rec| rec.author == worker)
            .map(|rec| rec.ts)
            .max();
        latest = latest.max(edited).max(recorded);
    }
    latest
}

fn find_git_dir_and_root(start_dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut cur = start_dir;
    loop {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            return Some((cur.to_path_buf(), dot_git));
        }
        if dot_git.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dot_git) {
                if let Some(raw_target) = content
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("gitdir:"))
                {
                    let target = PathBuf::from(raw_target.trim());
                    let git_dir = if target.is_absolute() {
                        target
                    } else {
                        cur.join(target)
                    };
                    return Some((cur.to_path_buf(), git_dir));
                }
            }
            return None;
        }
        cur = cur.parent()?;
    }
}

fn resolve_git_common_dir(git_dir: &Path) -> PathBuf {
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
            if resolved.is_dir() {
                return resolved;
            }
        }
    }
    git_dir.to_path_buf()
}

fn resolve_git_config_path(git_dir: &Path) -> PathBuf {
    let common_cfg = resolve_git_common_dir(git_dir).join("config");
    if common_cfg.is_file() {
        return common_cfg;
    }
    git_dir.join("config")
}

#[cfg(test)]
mod tests {
    use super::git_worktree_lease_key_input;

    #[test]
    fn worktree_and_main_repo_share_lease_key_while_other_kb_and_non_git_differ() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt = tmp.path().join("wt");
        let outside = tmp.path().join("outside");

        // Main repo with .git/ directory and two KBs
        std::fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
        std::fs::create_dir_all(repo.join("kb")).unwrap();
        std::fs::create_dir_all(repo.join("kb-other")).unwrap();

        // Linked worktree pointing at main repo's .git/worktrees/wt with commondir=../..
        std::fs::create_dir_all(wt.join("kb")).unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        std::fs::write(repo.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();

        // Directory outside git
        std::fs::create_dir_all(&outside).unwrap();

        let main_key = git_worktree_lease_key_input(&repo.join("kb")).unwrap();
        let wt_key = git_worktree_lease_key_input(&wt.join("kb")).unwrap();
        let other_kb_key = git_worktree_lease_key_input(&repo.join("kb-other")).unwrap();

        assert_eq!(
            main_key, wt_key,
            "main repo and linked worktree must share lease key"
        );
        assert_ne!(
            main_key, other_kb_key,
            "distinct KBs in one repo must not collide"
        );
        assert!(git_worktree_lease_key_input(&outside).is_none());
    }
}
