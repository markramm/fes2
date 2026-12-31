//! `changes --git <from>[..<to>]`: what changed between two commits, from git itself. It reads
//! no cache and sees only committed work.

use crate::commit::git::{git_repo_root, path_to_posix, run_git_ro, run_git_ro_untrimmed};
use crate::library::KbHandle;
use fes2_index::SqliteIndex;
use fes2_model::{ErrorCode, FesError, GitChangesOutcome, GitCommitSummary, GitFileChange};
use std::collections::BTreeSet;
use std::path::Path;

pub(super) fn exec_git_changes(
    library: &str,
    handles: &[&KbHandle],
    index: &SqliteIndex,
    range: &str,
) -> Result<GitChangesOutcome, FesError> {
    let (from, to) = parse_range(range)?;
    let mut commits = Vec::new();
    let mut seen_commits = BTreeSet::new();
    let mut files = Vec::new();
    for handle in handles {
        let root = std::fs::canonicalize(handle.root_dir())
            .map_err(|e| FesError::new(ErrorCode::IoError, format!("cannot read KB root: {e}")))?;
        let repo = git_repo_root(&root).map_err(|_| not_in_git(handle.name()))?;
        let prefix = path_to_posix(root.strip_prefix(&repo).unwrap_or(Path::new("")));
        let pathspec = if prefix.is_empty() {
            ".".to_owned()
        } else {
            prefix.clone()
        };
        let (from_sha, to_sha) = (verify_commit(&repo, from)?, verify_commit(&repo, to)?);
        let log = run_git_ro(
            &repo,
            &[
                "log",
                "--format=%H%x1f%an%x1f%aI%x1f%s",
                &format!("{from_sha}..{to_sha}"),
                "--",
                &pathspec,
            ],
        )?;
        for line in log.lines() {
            let mut parts = line.splitn(4, '\u{1f}');
            let (Some(sha), Some(author), Some(date), Some(subject)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            if seen_commits.insert(sha.to_owned()) {
                commits.push(GitCommitSummary {
                    sha: sha.to_owned(),
                    author: author.to_owned(),
                    date: date.to_owned(),
                    subject: subject.to_owned(),
                });
            }
        }
        let diff = run_git_ro_untrimmed(
            &repo,
            &[
                "diff",
                "--name-status",
                "-M",
                "-z",
                &from_sha,
                &to_sha,
                "--",
                &pathspec,
            ],
        )?;
        files.extend(parse_name_status(&diff, &prefix, handle.name(), index)?);
    }
    Ok(GitChangesOutcome {
        library: library.to_owned(),
        from: from.to_owned(),
        to: to.to_owned(),
        commits,
        files,
    })
}

fn parse_range(range: &str) -> Result<(&str, &str), FesError> {
    let range = range.trim();
    let (from, to) = match range.split_once("..") {
        Some((from, to)) => (from, if to.is_empty() { "HEAD" } else { to }),
        None => (range, "HEAD"),
    };
    for rev in [from, to] {
        if rev.is_empty() || rev.starts_with('-') || rev.chars().any(char::is_whitespace) {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("'git' must be <rev> or <rev>..<rev>; got '{range}'"),
            ));
        }
    }
    Ok((from, to))
}

fn verify_commit(repo: &Path, rev: &str) -> Result<String, FesError> {
    run_git_ro(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{rev}^{{commit}}"),
        ],
    )
    .ok()
    .filter(|sha| !sha.is_empty())
    .ok_or_else(|| FesError::new(ErrorCode::NotFound, format!("git has no commit '{rev}'")))
}

fn not_in_git(kb: &str) -> FesError {
    FesError::new(
        ErrorCode::InvalidArgument,
        format!("knowledge base '{kb}' is not in a git repository"),
    )
    .with_suggestion("Use 'fes changes --since' to read the change log instead.")
}

/// Reads `git diff --name-status -z` output: `<status>\0<path>\0`, or for a rename or copy
/// `<status>\0<from>\0<to>\0`. Paths are relative to the repository; `prefix` is the KB's folder.
fn parse_name_status(
    raw: &str,
    prefix: &str,
    kb: &str,
    index: &SqliteIndex,
) -> Result<Vec<GitFileChange>, FesError> {
    let in_kb = |path: &str| -> String {
        if prefix.is_empty() {
            path.to_owned()
        } else {
            path.strip_prefix(prefix)
                .map_or(path, |p| p.trim_start_matches('/'))
                .to_owned()
        }
    };
    let mut fields = raw.split('\0').filter(|f| !f.is_empty());
    let mut out = Vec::new();
    while let Some(status) = fields.next() {
        let kind = status.chars().next().unwrap_or('M');
        let (from_path, path) = if matches!(kind, 'R' | 'C') {
            let (Some(from), Some(to)) = (fields.next(), fields.next()) else {
                break;
            };
            (Some(in_kb(from)), in_kb(to))
        } else {
            let Some(path) = fields.next() else { break };
            (None, in_kb(path))
        };
        let status = match kind {
            'A' | 'C' => "added",
            'D' => "deleted",
            'R' => "renamed",
            _ => "modified",
        };
        let id = if status == "deleted" {
            None
        } else {
            index.entry_id_by_rel_path(kb, &path)?
        };
        out.push(GitFileChange {
            kb: kb.to_owned(),
            path,
            status: status.to_owned(),
            from_path: from_path.filter(|_| status == "renamed"),
            id,
        });
    }
    Ok(out)
}
