use crate::authz::ScopedLibrary;
use crate::ops_read::locate_entry;
use fes2_index::SqliteIndex;
use fes2_model::{Capability, CommitOutcome, CommitRequest, EntryId, ErrorCode, FesError};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn run_git(repo_root: &Path, args: &[&str]) -> Result<String, FesError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(args)
        .output()
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("failed running git: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        return Err(FesError::new(
            ErrorCode::IoError,
            format!("git {} failed: {detail}", args.join(" ")),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn git_repo_root(dir: &Path) -> Result<PathBuf, FesError> {
    let raw = run_git(dir, &["rev-parse", "--show-toplevel"])?;
    std::fs::canonicalize(&raw).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed canonicalizing git root '{raw}': {e}"),
        )
    })
}

fn is_tracked_in_git(repo_root: &Path, rel_posix: &str) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(repo_root)
        .args(["ls-files", "--error-unmatch", "--", rel_posix])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn resolve_commit_targets(
    scoped: &ScopedLibrary<'_>,
    index: &SqliteIndex,
    req: &CommitRequest,
) -> Result<(PathBuf, Vec<String>), FesError> {
    let mut repo_root: Option<PathBuf> = None;
    let mut rel_paths = BTreeSet::new();

    for raw_id in &req.ids {
        let (handle, clean_id, rel_md) =
            locate_entry(scoped, index, req.kb.as_deref(), raw_id, Capability::Admin)?;
        let this_root = git_repo_root(handle.root_dir())?;
        if let Some(prev) = &repo_root {
            if prev != &this_root {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "all entries in one commit must belong to the same Git repository ({} vs {})",
                        prev.display(),
                        this_root.display()
                    ),
                ));
            }
        } else {
            repo_root = Some(this_root.clone());
        }

        let kb_canon = std::fs::canonicalize(handle.root_dir())
            .map_err(|e| FesError::new(ErrorCode::IoError, e.to_string()))?;
        let kb_prefix = kb_canon.strip_prefix(&this_root).map_err(|_| {
            FesError::new(
                ErrorCode::IoError,
                format!(
                    "KB root '{}' is outside Git root '{}'",
                    kb_canon.display(),
                    this_root.display()
                ),
            )
        })?;

        rel_paths.insert(kb_prefix.join(&rel_md).to_string_lossy().replace('\\', "/"));

        let eid = EntryId::parse_lenient(&clean_id)?;
        let meta_rel = format!(".kb/meta/{}", eid.encoded_meta_filename());
        let meta_repo_rel = kb_prefix
            .join(&meta_rel)
            .to_string_lossy()
            .replace('\\', "/");
        if handle.root_dir().join(&meta_rel).exists()
            || is_tracked_in_git(&this_root, &meta_repo_rel)
        {
            rel_paths.insert(meta_repo_rel);
        }
    }

    let root = repo_root.ok_or_else(|| {
        FesError::new(ErrorCode::InvalidArgument, "no entries resolved for commit")
    })?;
    Ok((root, rel_paths.into_iter().collect()))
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

    let (root, committed_paths) = resolve_commit_targets(scoped, index, req)?;

    let mut status_args = vec!["status", "--porcelain", "--"];
    status_args.extend(committed_paths.iter().map(String::as_str));
    let dirty_status = run_git(&root, &status_args)?;
    if dirty_status.trim().is_empty() {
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
            committed_paths,
            dry_run: true,
        });
    }

    let has_head = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .is_ok_and(|o| o.status.success());

    if !has_head {
        let cached = run_git(&root, &["diff", "--cached", "--name-only"])?;
        let target_set: BTreeSet<&str> = committed_paths.iter().map(String::as_str).collect();
        if cached
            .lines()
            .any(|p| !p.trim().is_empty() && !target_set.contains(p.trim()))
        {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "cannot run path-scoped commit on an unborn Git repository with unrelated staged files; create an initial commit first",
            ));
        }
    }

    let existing_paths: Vec<&str> = committed_paths
        .iter()
        .filter(|p| root.join(p.as_str()).exists())
        .map(String::as_str)
        .collect();
    if !existing_paths.is_empty() {
        let mut add_args = vec!["add", "--"];
        add_args.extend(existing_paths);
        let _ = run_git(&root, &add_args)?;
    }

    if has_head {
        let mut commit_args = vec!["commit", "--only", "-m", req.message.as_str(), "--"];
        commit_args.extend(committed_paths.iter().map(String::as_str));
        let _ = run_git(&root, &commit_args)?;
    } else {
        let _ = run_git(&root, &["commit", "-m", req.message.as_str()])?;
    }
    let sha = run_git(&root, &["rev-parse", "--short", "HEAD"])?;

    Ok(CommitOutcome {
        library: scoped.library_name().to_owned(),
        repo_root: root.to_string_lossy().into_owned(),
        commit_sha: Some(sha),
        committed_paths,
        dry_run: false,
    })
}
