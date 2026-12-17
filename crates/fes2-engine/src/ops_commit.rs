use crate::authz::ScopedLibrary;
use crate::library::KbHandle;
use crate::ops_commit_git::{
    ensure_path_within_kb, ensure_repo_not_in_progress, find_deleted_md_paths_for_id, git_has_head,
    git_repo_root, is_tracked_in_git_or_head, join_repo_rel, list_staged_diff_paths,
    parse_nul_paths, run_git_raw, run_git_ro, run_git_rw, KbGitScope, DEFAULT_LOCK_RETRY_BUDGET,
};
use crate::ops_meta::is_delete_tombstone;
use crate::ops_read::locate_entry;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, CommitOutcome, CommitRequest, EntryId, ErrorCode, FesError};
use fes2_patch::parse_meta_jsonl;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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

fn meta_file_has_delete_tombstone(abs_path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(abs_path) else {
        return false;
    };
    let Ok(records) = parse_meta_jsonl(&raw) else {
        return false;
    };
    records.last().is_some_and(is_delete_tombstone)
}

fn collect_live_entry_paths(
    handle: &KbHandle,
    clean_id: &str,
    rel_md: &str,
    repo_root_slot: &mut Option<PathBuf>,
    rel_paths: &mut BTreeSet<String>,
) -> Result<(), FesError> {
    let (this_root, kb_canon, kb_prefix) = kb_repo_layout(handle)?;
    same_repo_root(repo_root_slot, &this_root)?;
    ensure_path_within_kb(&kb_canon, handle.root_dir(), rel_md)?;

    rel_paths.insert(join_repo_rel(&kb_prefix, rel_md));

    let has_head = git_has_head(&this_root);
    let scope = KbGitScope {
        repo_root: &this_root,
        kb_prefix: &kb_prefix,
        kb_canon: &kb_canon,
        handle,
        has_head,
    };
    for old_repo_rel in find_deleted_md_paths_for_id(&scope, clean_id)? {
        rel_paths.insert(old_repo_rel);
    }

    let eid = EntryId::parse_lenient(clean_id)?;
    let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
    let meta_repo_rel = join_repo_rel(&kb_prefix, &meta_rel);
    let meta_abs = handle.root_dir().join(&meta_rel);
    if meta_abs.exists()
        || meta_abs.symlink_metadata().is_ok()
        || is_tracked_in_git_or_head(&this_root, &meta_repo_rel, has_head)
    {
        ensure_path_within_kb(&kb_canon, handle.root_dir(), &meta_rel)?;
        rel_paths.insert(meta_repo_rel);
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
        let meta_exists = meta_abs.exists() || meta_abs.symlink_metadata().is_ok();
        let meta_tracked = is_tracked_in_git_or_head(&this_root, &meta_repo_rel, has_head);
        let meta_tombstoned = meta_abs.exists() && meta_file_has_delete_tombstone(&meta_abs);
        let meta_git_deleted = !meta_exists && meta_tracked;
        if meta_tombstoned || meta_git_deleted {
            meta_anchor = true;
        }
        if meta_exists || meta_tracked {
            ensure_path_within_kb(&kb_canon, handle.root_dir(), &meta_rel)?;
            meta_repo_rel_opt = Some(meta_repo_rel);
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
    repo_root_slot: &mut Option<PathBuf>,
    rel_paths: &mut BTreeSet<String>,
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
            scoped.require_capability(found.handle.name(), Capability::Admin)?;
            same_repo_root(repo_root_slot, &found.repo_root)?;
            for path in found.paths {
                rel_paths.insert(path);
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
) -> Result<(PathBuf, Vec<String>), FesError> {
    let mut repo_root: Option<PathBuf> = None;
    let mut rel_paths = BTreeSet::new();

    for raw_id in &req.ids {
        match locate_entry(scoped, index, req.kb.as_deref(), raw_id, Capability::Admin) {
            Ok((handle, clean_id, rel_md)) => {
                collect_live_entry_paths(
                    handle,
                    &clean_id,
                    &rel_md,
                    &mut repo_root,
                    &mut rel_paths,
                )?;
            }
            Err(err) if err.code == ErrorCode::NotFound => {
                collect_deleted_entry_paths(
                    scoped,
                    req.kb.as_deref(),
                    raw_id,
                    err,
                    &mut repo_root,
                    &mut rel_paths,
                )?;
            }
            Err(err) => return Err(err),
        }
    }

    let root = repo_root.ok_or_else(|| {
        FesError::new(ErrorCode::InvalidArgument, "no entries resolved for commit")
    })?;
    Ok((root, rel_paths.into_iter().collect()))
}

fn parse_porcelain_z_dirty_paths(raw: &[u8]) -> Vec<String> {
    let mut dirty = BTreeSet::new();
    for rec in raw.split(|&b| b == 0) {
        if rec.len() >= 4 && rec[2] == b' ' {
            let path = String::from_utf8_lossy(&rec[3..]).into_owned();
            if !path.is_empty() {
                dirty.insert(path);
            }
        }
    }
    dirty.into_iter().collect()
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

    let (root, candidate_paths) = resolve_commit_targets(scoped, index, req)?;
    ensure_repo_not_in_progress(&root)?;

    let mut status_args = vec!["status", "--porcelain=v1", "-z", "--no-renames", "--"];
    status_args.extend(candidate_paths.iter().map(String::as_str));
    let dirty_raw = run_git_raw(&root, &status_args, true, DEFAULT_LOCK_RETRY_BUDGET)?;
    let dirty_paths = parse_porcelain_z_dirty_paths(&dirty_raw);
    if dirty_paths.is_empty() {
        return Ok(CommitOutcome {
            library: scoped.library_name().to_owned(),
            repo_root: root.to_string_lossy().into_owned(),
            commit_sha: None,
            committed_paths: Vec::new(),
            dry_run: req.dry_run,
        });
    }

    if req.dry_run {
        return Ok(CommitOutcome {
            library: scoped.library_name().to_owned(),
            repo_root: root.to_string_lossy().into_owned(),
            commit_sha: None,
            committed_paths: dirty_paths,
            dry_run: true,
        });
    }

    let has_head = git_has_head(&root);
    if !has_head {
        let cached_raw = run_git_raw(
            &root,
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
    }

    stage_scoped_paths(&root, &candidate_paths)?;
    let staged_paths = list_staged_diff_paths(&root, &candidate_paths, has_head)?;
    if staged_paths.is_empty() {
        return Ok(CommitOutcome {
            library: scoped.library_name().to_owned(),
            repo_root: root.to_string_lossy().into_owned(),
            commit_sha: None,
            committed_paths: Vec::new(),
            dry_run: false,
        });
    }

    let commit_stdout = if has_head {
        let mut commit_args = vec!["commit", "--only", "-m", req.message.as_str(), "--"];
        commit_args.extend(staged_paths.iter().map(String::as_str));
        run_git_rw(&root, &commit_args)?
    } else {
        run_git_rw(&root, &["commit", "-m", req.message.as_str()])?
    };
    let sha = match parse_commit_sha_from_output(&commit_stdout) {
        Some(s) => s,
        None => run_git_ro(&root, &["rev-parse", "--short", "HEAD"])?,
    };

    Ok(CommitOutcome {
        library: scoped.library_name().to_owned(),
        repo_root: root.to_string_lossy().into_owned(),
        commit_sha: Some(sha),
        committed_paths: staged_paths,
        dry_run: false,
    })
}

fn parse_commit_sha_from_output(stdout: &str) -> Option<String> {
    let first_line = stdout.lines().next()?.trim();
    let rest = first_line.strip_prefix('[')?;
    let bracket_end = rest.find(']')?;
    let candidate = rest[..bracket_end].split_whitespace().last()?;
    if candidate.len() >= 7 && candidate.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(candidate.to_owned())
    } else {
        None
    }
}
