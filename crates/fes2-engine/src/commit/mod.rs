//! `fes commit`: stages and commits named entries, and nothing else in the working tree.

pub(crate) mod git;
pub(crate) mod path;

use crate::authz::ScopedLibrary;
use crate::commit::git::{
    ensure_repo_not_in_progress, find_deleted_md_paths_for_id, git_has_head, git_repo_root,
    is_tracked_in_git_or_head, join_repo_rel, list_staged_diff_paths, parse_nul_paths, run_git_raw,
    run_git_ro, run_git_rw, KbGitScope, UnbornCommitLock, DEFAULT_LOCK_RETRY_BUDGET,
};
use crate::commit::path::ensure_path_within_kb;
use crate::library::KbHandle;
use crate::read::locate_entry;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, CommitOutcome, CommitRequest, EntryId, ErrorCode, FesError};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Default)]
struct TargetAccumulator {
    repo_root: Option<PathBuf>,
    rel_paths: BTreeSet<String>,
    path_kbs: BTreeMap<String, String>,
    all_kbs: BTreeSet<String>,
}

impl TargetAccumulator {
    fn insert_path(&mut self, kb: &str, path: String) {
        self.all_kbs.insert(kb.to_owned());
        self.path_kbs.insert(path.clone(), kb.to_owned());
        self.rel_paths.insert(path);
    }
}

struct CommitTargets {
    root: PathBuf,
    candidate_paths: Vec<String>,
    path_kbs: BTreeMap<String, String>,
    all_kbs: BTreeSet<String>,
}

impl CommitTargets {
    fn kbs_for_paths(&self, paths: &[String]) -> Vec<String> {
        if paths.is_empty() {
            return Vec::new();
        }
        let mut kbs = BTreeSet::new();
        for path in paths {
            if let Some(kb) = self.path_kbs.get(path) {
                kbs.insert(kb.clone());
            } else {
                kbs.extend(self.all_kbs.iter().cloned());
            }
        }
        kbs.into_iter().collect()
    }
}

fn same_repo_root(repo_root: &mut Option<PathBuf>, candidate: &Path) -> Result<(), FesError> {
    if let Some(prev) = repo_root.as_ref() {
        if prev != candidate {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "all entries in one commit must belong to the same Git repository ({} vs {})",
                    prev.display(),
                    candidate.display()
                ),
            ));
        }
    } else {
        *repo_root = Some(candidate.to_path_buf());
    }
    Ok(())
}

fn kb_repo_layout(handle: &KbHandle) -> Result<(PathBuf, PathBuf, PathBuf), FesError> {
    let repo_root = git_repo_root(handle.root_dir())?;
    let kb_canon = std::fs::canonicalize(handle.root_dir())
        .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
    let kb_prefix = kb_canon
        .strip_prefix(&repo_root)
        .map_err(|_| {
            FesError::new(
                ErrorCode::IoError,
                format!(
                    "KB root '{}' is outside Git root '{}'",
                    kb_canon.display(),
                    repo_root.display()
                ),
            )
        })?
        .to_path_buf();
    Ok((repo_root, kb_canon, kb_prefix))
}

/// `true` when `abs_path` is there, dangling symlinks included, under exactly that letter case.
fn record_file_exists(abs_path: &Path) -> bool {
    abs_path.symlink_metadata().is_ok() && fes2_index::stored_case_variant(abs_path).is_none()
}

fn meta_file_has_delete_tombstone(abs_path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(abs_path) else {
        return false;
    };
    fes2_model::parse_meta_jsonl_bytes_tolerant(&bytes).ended_at_delete_boundary
}

fn collect_live_entry_paths(
    handle: &KbHandle,
    clean_id: &str,
    rel_md: &str,
    acc: &mut TargetAccumulator,
) -> Result<(), FesError> {
    let (this_root, kb_canon, kb_prefix) = kb_repo_layout(handle)?;
    same_repo_root(&mut acc.repo_root, &this_root)?;
    ensure_path_within_kb(&kb_canon, rel_md)?;

    acc.insert_path(handle.name(), join_repo_rel(&kb_prefix, rel_md));

    let has_head = git_has_head(&this_root);
    let scope = KbGitScope {
        repo_root: &this_root,
        kb_prefix: &kb_prefix,
        kb_canon: &kb_canon,
        handle,
        has_head,
    };
    for old_repo_rel in find_deleted_md_paths_for_id(&scope, clean_id)? {
        acc.insert_path(handle.name(), old_repo_rel);
    }

    let eid = EntryId::parse_lenient(clean_id)?;
    let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
    let meta_repo_rel = join_repo_rel(&kb_prefix, &meta_rel);
    let meta_abs = handle.root_dir().join(&meta_rel);
    if record_file_exists(&meta_abs)
        || is_tracked_in_git_or_head(&this_root, &meta_repo_rel, has_head)
    {
        ensure_path_within_kb(&kb_canon, &meta_rel)?;
        acc.insert_path(handle.name(), meta_repo_rel);
    }
    Ok(())
}

struct DeletedKbMatch<'a> {
    handle: &'a KbHandle,
    repo_root: PathBuf,
    paths: Vec<String>,
}

fn inspect_kb_for_deleted_entry<'a>(
    handle: &'a KbHandle,
    id_part: &str,
    explicit_kb: bool,
) -> Result<Option<DeletedKbMatch<'a>>, FesError> {
    let (this_root, kb_canon, kb_prefix) = match kb_repo_layout(handle) {
        Ok(v) => v,
        Err(_err) if !explicit_kb => return Ok(None),
        Err(err) => return Err(err),
    };
    let has_head = git_has_head(&this_root);
    let scope = KbGitScope {
        repo_root: &this_root,
        kb_prefix: &kb_prefix,
        kb_canon: &kb_canon,
        handle,
        has_head,
    };
    let deleted_mds = find_deleted_md_paths_for_id(&scope, id_part)?;

    let mut meta_repo_rel_opt = None;
    let mut meta_anchor = false;
    if let Ok(eid) = EntryId::parse_lenient(id_part) {
        let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
        let meta_repo_rel = join_repo_rel(&kb_prefix, &meta_rel);
        let meta_abs = handle.root_dir().join(&meta_rel);
        let meta_exists = record_file_exists(&meta_abs);
        let meta_tracked = is_tracked_in_git_or_head(&this_root, &meta_repo_rel, has_head);
        if meta_exists || meta_tracked {
            ensure_path_within_kb(&kb_canon, &meta_rel)?;
            meta_repo_rel_opt = Some(meta_repo_rel);
        }
        let meta_tombstoned = meta_exists && meta_file_has_delete_tombstone(&meta_abs);
        let meta_git_deleted = !meta_exists && meta_tracked;
        if meta_tombstoned || meta_git_deleted {
            meta_anchor = true;
        }
    }

    if deleted_mds.is_empty() && !meta_anchor {
        return Ok(None);
    }

    let mut paths = deleted_mds;
    if let Some(meta_repo_rel) = meta_repo_rel_opt {
        paths.push(meta_repo_rel);
    }
    Ok(Some(DeletedKbMatch {
        handle,
        repo_root: this_root,
        paths,
    }))
}

fn collect_deleted_entry_paths(
    scoped: &ScopedLibrary<'_>,
    req_kb: Option<&str>,
    raw_id: &str,
    not_found_err: FesError,
    acc: &mut TargetAccumulator,
) -> Result<(), FesError> {
    let (prefix_kb, id_part) = fes2_model::split_entry_ref(raw_id);
    let effective_kb = prefix_kb.or(req_kb);
    let handles: Vec<&KbHandle> = if let Some(kb) = effective_kb {
        let handle = scoped.resolve_kb_for(Some(kb), Capability::Read)?;
        scoped.require_capability(handle.name(), Capability::Admin)?;
        vec![handle]
    } else {
        scoped.authorized_handles(Capability::Read)
    };

    let mut matches = Vec::new();
    for handle in handles {
        if let Some(found) = inspect_kb_for_deleted_entry(handle, id_part, effective_kb.is_some())?
        {
            matches.push(found);
        }
    }

    match matches.len() {
        0 => Err(not_found_err),
        1 => {
            let found = matches.remove(0);
            let kb = found.handle.name();
            scoped.require_capability(kb, Capability::Admin)?;
            if effective_kb.is_none() {
                scoped.require_no_unreadable_rival(kb, id_part, Capability::Admin)?;
            }
            same_repo_root(&mut acc.repo_root, &found.repo_root)?;
            for path in found.paths {
                acc.insert_path(found.handle.name(), path);
            }
            Ok(())
        }
        _ => {
            let cands: Vec<String> = matches.iter().map(|m| m.handle.name().to_owned()).collect();
            Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!(
                    "deleted entry '{id_part}' matches multiple KBs ({}); disambiguate with -k <kb> or '<kb>:{id_part}'",
                    cands.join(", ")
                ),
            )
            .with_candidate_kbs(cands))
        }
    }
}

fn resolve_commit_targets(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &CommitRequest,
) -> Result<CommitTargets, FesError> {
    let mut acc = TargetAccumulator::default();

    for raw_id in &req.ids {
        match locate_entry(scoped, index, req.kb.as_deref(), raw_id, Capability::Admin) {
            Ok((handle, clean_id, rel_md)) => {
                collect_live_entry_paths(handle, &clean_id, &rel_md, &mut acc)?;
            }
            Err(err) if err.code == ErrorCode::NotFound => {
                collect_deleted_entry_paths(scoped, req.kb.as_deref(), raw_id, err, &mut acc)?;
            }
            Err(err) => return Err(err),
        }
    }

    let root = acc.repo_root.ok_or_else(|| {
        FesError::new(ErrorCode::InvalidArgument, "no entries resolved for commit")
    })?;
    Ok(CommitTargets {
        root,
        candidate_paths: acc.rel_paths.into_iter().collect(),
        path_kbs: acc.path_kbs,
        all_kbs: acc.all_kbs,
    })
}

fn dirty_records_for_candidates(
    root: &Path,
    candidate_paths: &[String],
) -> Result<Vec<(char, char, String)>, FesError> {
    let mut status_args = vec![
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--",
    ];
    status_args.extend(candidate_paths.iter().map(String::as_str));
    let dirty_raw = run_git_raw(root, &status_args, true, DEFAULT_LOCK_RETRY_BUDGET)?;
    let mut out = Vec::new();
    for rec in dirty_raw.split(|&b| b == 0) {
        if rec.len() >= 4 && rec[2] == b' ' {
            let path = String::from_utf8_lossy(&rec[3..]).into_owned();
            if !path.is_empty() {
                out.push((rec[0] as char, rec[1] as char, path));
            }
        }
    }
    Ok(out)
}

fn ensure_unborn_has_no_unrelated_staged(
    root: &Path,
    candidate_paths: &[String],
) -> Result<(), FesError> {
    let cached_raw = run_git_raw(
        root,
        &["diff", "--cached", "--name-only", "-z", "--no-renames"],
        true,
        DEFAULT_LOCK_RETRY_BUDGET,
    )?;
    let target_set: BTreeSet<&str> = candidate_paths.iter().map(String::as_str).collect();
    if parse_nul_paths(&cached_raw)
        .iter()
        .any(|p| !target_set.contains(p.as_str()))
    {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "cannot run path-scoped commit on an unborn Git repository with unrelated staged files; create an initial commit first",
        ));
    }
    Ok(())
}

fn stage_scoped_paths(root: &Path, candidate_paths: &[String]) -> Result<(), FesError> {
    let existing_paths: Vec<&str> = candidate_paths
        .iter()
        .filter(|p| {
            let full = root.join(p.as_str());
            full.exists() || full.symlink_metadata().is_ok()
        })
        .map(String::as_str)
        .collect();
    if !existing_paths.is_empty() {
        let mut add_args = vec!["add", "--"];
        add_args.extend(existing_paths);
        let _ = run_git_rw(root, &add_args)?;
    }

    let missing_paths: Vec<&str> = candidate_paths
        .iter()
        .filter(|p| {
            let full = root.join(p.as_str());
            !full.exists() && full.symlink_metadata().is_err()
        })
        .map(String::as_str)
        .collect();
    if !missing_paths.is_empty() {
        let mut rm_args = vec!["rm", "--cached", "--ignore-unmatch", "-f", "--"];
        rm_args.extend(missing_paths);
        let _ = run_git_rw(root, &rm_args)?;
    }
    Ok(())
}

fn noop_outcome(library: &str, root: &Path, dry_run: bool) -> CommitOutcome {
    CommitOutcome {
        library: library.to_owned(),
        repo_root: root.to_string_lossy().into_owned(),
        commit_sha: None,
        committed_paths: Vec::new(),
        committed_kbs: Vec::new(),
        dry_run,
    }
}

fn finalize_commit_outcome(
    library: &str,
    targets: &CommitTargets,
    staged_paths: Vec<String>,
    commit_stdout: &str,
) -> Result<CommitOutcome, FesError> {
    let sha = match parse_commit_sha_from_output(commit_stdout) {
        Some(s) => s,
        None => run_git_ro(&targets.root, &["rev-parse", "--short", "HEAD"])?,
    };
    let committed_kbs = targets.kbs_for_paths(&staged_paths);
    Ok(CommitOutcome {
        library: library.to_owned(),
        repo_root: targets.root.to_string_lossy().into_owned(),
        commit_sha: Some(sha),
        committed_paths: staged_paths,
        committed_kbs,
        dry_run: false,
    })
}

fn execute_unborn_commit(
    library: &str,
    targets: &CommitTargets,
    message: &str,
) -> Result<Option<CommitOutcome>, FesError> {
    let _unborn_guard = UnbornCommitLock::acquire(&targets.root)?;
    if git_has_head(&targets.root) {
        return Ok(None);
    }
    ensure_unborn_has_no_unrelated_staged(&targets.root, &targets.candidate_paths)?;
    stage_scoped_paths(&targets.root, &targets.candidate_paths)?;
    let staged_paths = list_staged_diff_paths(&targets.root, &targets.candidate_paths, false)?;
    if staged_paths.is_empty() {
        return Ok(Some(noop_outcome(library, &targets.root, false)));
    }
    let commit_stdout = run_git_rw(&targets.root, &["commit", "-m", message])?;
    Ok(Some(finalize_commit_outcome(
        library,
        targets,
        staged_paths,
        &commit_stdout,
    )?))
}

fn execute_head_commit(
    library: &str,
    targets: &CommitTargets,
    message: &str,
) -> Result<CommitOutcome, FesError> {
    let _commit_guard = UnbornCommitLock::acquire(&targets.root)?;
    stage_scoped_paths(&targets.root, &targets.candidate_paths)?;
    let staged_paths = list_staged_diff_paths(&targets.root, &targets.candidate_paths, true)?;
    if staged_paths.is_empty() {
        return Ok(noop_outcome(library, &targets.root, false));
    }

    let mut commit_args = vec!["commit", "--only", "-m", message, "--"];
    commit_args.extend(staged_paths.iter().map(String::as_str));
    match run_git_rw(&targets.root, &commit_args) {
        Ok(stdout) => finalize_commit_outcome(library, targets, staged_paths, &stdout),
        Err(err) if err.code == ErrorCode::IoError => {
            let still_staged =
                list_staged_diff_paths(&targets.root, &targets.candidate_paths, true)?;
            let still_dirty =
                dirty_records_for_candidates(&targets.root, &targets.candidate_paths)?;
            if still_staged.is_empty() && still_dirty.is_empty() {
                Ok(noop_outcome(library, &targets.root, false))
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

pub fn exec_commit(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &CommitRequest,
) -> Result<CommitOutcome, FesError> {
    if req.ids.is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "commit requires at least one entry ID",
        ));
    }
    if req.message.trim().is_empty() {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "commit requires a non-empty -m <MESSAGE>",
        ));
    }

    let targets = resolve_commit_targets(scoped, index, req)?;
    ensure_repo_not_in_progress(&targets.root)?;

    let dirty_records = dirty_records_for_candidates(&targets.root, &targets.candidate_paths)?;
    if dirty_records.is_empty() {
        return Ok(noop_outcome(
            scoped.library_name(),
            &targets.root,
            req.dry_run,
        ));
    }

    let has_head = git_has_head(&targets.root);

    if req.dry_run {
        if !has_head {
            // `execute_unborn_commit` repeats this for real commits. Either way it must hold the
            // lock: another first commit stages its own files before it creates HEAD.
            let _unborn_guard = UnbornCommitLock::acquire(&targets.root)?;
            if !git_has_head(&targets.root) {
                ensure_unborn_has_no_unrelated_staged(&targets.root, &targets.candidate_paths)?;
            }
        }
        let preview_paths: Vec<String> = dirty_records
            .into_iter()
            .filter(|(x, y, _)| !(*x == 'A' && *y == 'D'))
            .map(|(_, _, p)| p)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let committed_kbs = targets.kbs_for_paths(&preview_paths);
        return Ok(CommitOutcome {
            library: scoped.library_name().to_owned(),
            repo_root: targets.root.to_string_lossy().into_owned(),
            commit_sha: None,
            committed_paths: preview_paths,
            committed_kbs,
            dry_run: true,
        });
    }

    if !has_head {
        if let Some(outcome) =
            execute_unborn_commit(scoped.library_name(), &targets, req.message.as_str())?
        {
            return Ok(outcome);
        }
    }

    execute_head_commit(scoped.library_name(), &targets, req.message.as_str())
}

fn is_lower_hex_sha(token: &str) -> bool {
    (4..=40).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_commit_sha_from_output(stdout: &str) -> Option<String> {
    for raw_line in stdout.lines().rev() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix('[') else {
            continue;
        };
        for (idx, _) in rest.match_indices(']') {
            let after = &rest[idx + 1..];
            if !after.is_empty() && !after.starts_with(' ') {
                continue;
            }
            let inside = &rest[..idx];
            let Some((prefix, candidate)) = inside.rsplit_once(char::is_whitespace) else {
                continue;
            };
            if !prefix.trim().is_empty() && is_lower_hex_sha(candidate) {
                return Some(candidate.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::parse_commit_sha_from_output;

    #[test]
    fn parses_commit_sha_across_hook_noise_short_abbrev_and_brackets() {
        assert_eq!(
            parse_commit_sha_from_output("[main 5592b11] delete a\n 1 file changed\n").as_deref(),
            Some("5592b11")
        );
        assert_eq!(
            parse_commit_sha_from_output("[main (root-commit) e4c6a2c] init\n").as_deref(),
            Some("e4c6a2c")
        );
        assert_eq!(
            parse_commit_sha_from_output("[detached HEAD a1b2] short abbrev\n").as_deref(),
            Some("a1b2")
        );
        assert_eq!(
            parse_commit_sha_from_output(
                "pre-commit: [ok]\npre-commit: [deadbeef]\n[feat/v[1] 9f0e] fix [bug]\n 1 file changed\n"
            )
            .as_deref(),
            Some("9f0e")
        );
        assert_eq!(parse_commit_sha_from_output("[deadbeef] hook only\n"), None);
    }
}
