//! Runs `git` for `fes commit`, retrying while another process holds Git's index lock.
//!
//! Also checks that no merge, rebase or similar is in progress, finds deleted entry files by id,
//! and lists staged paths.

use crate::commit::path::ensure_path_within_kb;
use crate::library::KbHandle;
use fes2_model::{EntryId, ErrorCode, FesError};
use fes2_patch::parse_entry_lenient;
use std::collections::hash_map::DefaultHasher;
use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(crate) const DEFAULT_LOCK_RETRY_BUDGET: Duration = Duration::from_secs(5);
const LOCK_RETRY_BASE_MS: u64 = 15;
const LOCK_RETRY_MAX_MS: u64 = 250;

pub(crate) struct KbGitScope<'a> {
    pub repo_root: &'a Path,
    pub kb_prefix: &'a Path,
    pub kb_canon: &'a Path,
    pub handle: &'a KbHandle,
    pub has_head: bool,
}

pub(crate) struct UnbornCommitLock {
    file: File,
}

impl UnbornCommitLock {
    pub(crate) fn acquire(repo_root: &Path) -> Result<Self, FesError> {
        let git_dir = PathBuf::from(run_git_ro(repo_root, &["rev-parse", "--absolute-git-dir"])?);
        let lock_path = git_dir.join(".fes2-unborn-commit.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(|e| {
                FesError::new(
                    ErrorCode::IoError,
                    format!(
                        "failed opening unborn commit lock '{}': {e}",
                        lock_path.display()
                    ),
                )
            })?;
        file.lock().map_err(|e| {
            FesError::new(
                ErrorCode::IoError,
                format!("failed acquiring unborn commit lock: {e}"),
            )
        })?;
        Ok(Self { file })
    }
}

impl Drop for UnbornCommitLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

pub(crate) fn path_to_posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

pub(crate) fn join_repo_rel(kb_prefix: &Path, rel_in_kb: &str) -> String {
    path_to_posix(&kb_prefix.join(rel_in_kb))
}

fn git_cmd(repo_root: &Path, read_only: bool) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env_remove("LC_ALL")
        .env("LC_MESSAGES", "C")
        .env("LANGUAGE", "C");
    if read_only {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    cmd
}

pub(crate) fn is_git_lock_contention(detail: &str) -> bool {
    let lower = detail.to_ascii_lowercase();
    let lock_file_contended = (lower.contains("index.lock") || lower.contains(".lock"))
        && (lower.contains("file exists") || lower.contains("another git process"));
    let ref_cas_contended = lower.contains("cannot lock ref")
        && (lower.contains("file exists")
            || lower.contains("another git process")
            || lower.contains("but expected"));
    lock_file_contended
        || ref_cas_contended
        || lower.contains("another git process seems to be running")
}

fn pseudo_jitter_ms(attempt: u32) -> u64 {
    let mut h = DefaultHasher::new();
    attempt.hash(&mut h);
    std::process::id().hash(&mut h);
    std::thread::current().id().hash(&mut h);
    if let Ok(d) = SystemTime::now().duration_since(UNIX_EPOCH) {
        d.subsec_nanos().hash(&mut h);
    }
    h.finish()
}

pub(crate) fn run_git_raw(
    repo_root: &Path,
    args: &[&str],
    read_only: bool,
    retry_budget: Duration,
) -> Result<Vec<u8>, FesError> {
    let started = Instant::now();
    let mut attempt = 0u32;

    loop {
        let out = git_cmd(repo_root, read_only)
            .args(args)
            .output()
            .map_err(|e| FesError::new(ErrorCode::IoError, format!("failed running git: {e}")))?;
        if out.status.success() {
            return Ok(out.stdout);
        }

        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };

        if is_git_lock_contention(detail) {
            let elapsed = started.elapsed();
            if elapsed >= retry_budget {
                return Err(FesError::new(
                    ErrorCode::Conflict,
                    format!(
                        "git {} timed out waiting for Git lock after {}ms: {detail}",
                        args.join(" "),
                        elapsed.as_millis()
                    ),
                )
                .with_retryable(true)
                .with_suggestion(
                    "Another Git process held .git/index.lock; retry 'fes commit', or remove a stale lock file if no Git process is running.",
                ));
            }
            let exp = LOCK_RETRY_BASE_MS
                .saturating_mul(1u64 << attempt.min(5))
                .min(LOCK_RETRY_MAX_MS);
            let jitter_span = (exp / 2).max(1);
            let jitter = pseudo_jitter_ms(attempt) % jitter_span;
            let remaining = retry_budget.saturating_sub(elapsed);
            let sleep_dur = Duration::from_millis(exp.saturating_add(jitter)).min(remaining);
            if !sleep_dur.is_zero() {
                std::thread::sleep(sleep_dur);
            }
            attempt = attempt.saturating_add(1);
            continue;
        }

        return Err(FesError::new(
            ErrorCode::IoError,
            format!("git {} failed: {detail}", args.join(" ")),
        ));
    }
}

pub(crate) fn run_git_ro(repo_root: &Path, args: &[&str]) -> Result<String, FesError> {
    let raw = run_git_raw(repo_root, args, true, DEFAULT_LOCK_RETRY_BUDGET)?;
    Ok(String::from_utf8_lossy(&raw).trim().to_owned())
}

pub(crate) fn run_git_ro_untrimmed(repo_root: &Path, args: &[&str]) -> Result<String, FesError> {
    let raw = run_git_raw(repo_root, args, true, DEFAULT_LOCK_RETRY_BUDGET)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

pub(crate) fn run_git_rw(repo_root: &Path, args: &[&str]) -> Result<String, FesError> {
    let raw = run_git_raw(repo_root, args, false, DEFAULT_LOCK_RETRY_BUDGET)?;
    Ok(String::from_utf8_lossy(&raw).trim().to_owned())
}

pub(crate) fn git_repo_root(dir: &Path) -> Result<PathBuf, FesError> {
    let raw = run_git_ro(dir, &["rev-parse", "--show-toplevel"])?;
    std::fs::canonicalize(&raw).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed canonicalizing git root '{raw}': {e}"),
        )
    })
}

pub(crate) fn git_has_head(repo_root: &Path) -> bool {
    git_cmd(repo_root, true)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .is_ok_and(|o| o.status.success())
}

pub(crate) fn ensure_repo_not_in_progress(repo_root: &Path) -> Result<(), FesError> {
    let git_dir = PathBuf::from(run_git_ro(repo_root, &["rev-parse", "--absolute-git-dir"])?);
    const MARKERS: [(&str, &str); 7] = [
        ("MERGE_HEAD", "merge"),
        ("REBASE_HEAD", "rebase"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("BISECT_LOG", "bisect"),
    ];
    for (marker, label) in MARKERS {
        if git_dir.join(marker).exists() {
            return Err(FesError::new(
                ErrorCode::Conflict,
                format!(
                    "refusing to commit while Git repository '{}' is in the middle of a {label} ({marker} present)",
                    repo_root.display()
                ),
            )
            .with_retryable(false)
            .with_suggestion(format!(
                "Finish or abort the in-progress Git {label} before running 'fes commit'."
            )));
        }
    }

    let unmerged = run_git_raw(
        repo_root,
        &["ls-files", "-u", "-z"],
        true,
        DEFAULT_LOCK_RETRY_BUDGET,
    )?;
    if !unmerged.is_empty() {
        return Err(FesError::new(
            ErrorCode::Conflict,
            format!(
                "refusing to commit while Git repository '{}' has unmerged index entries",
                repo_root.display()
            ),
        )
        .with_retryable(false)
        .with_suggestion("Resolve all unmerged conflicts before running 'fes commit'."));
    }
    Ok(())
}

pub(crate) fn is_tracked_in_git_or_head(repo_root: &Path, rel_posix: &str, has_head: bool) -> bool {
    let in_index = git_cmd(repo_root, true)
        .args(["ls-files", "--error-unmatch", "--", rel_posix])
        .output()
        .is_ok_and(|o| o.status.success());
    if in_index {
        return true;
    }
    if has_head {
        let spec = format!("HEAD:{rel_posix}");
        return git_cmd(repo_root, true)
            .args(["cat-file", "-e", &spec])
            .output()
            .is_ok_and(|o| o.status.success());
    }
    false
}

pub(crate) fn parse_porcelain_z_deleted(raw: &[u8]) -> Vec<(char, char, String)> {
    let mut out = Vec::new();
    for rec in raw.split(|&b| b == 0) {
        if rec.len() < 4 || rec[2] != b' ' {
            continue;
        }
        let x = rec[0] as char;
        let y = rec[1] as char;
        if x == 'D' || y == 'D' || x == 'T' || y == 'T' {
            let path = String::from_utf8_lossy(&rec[3..]).into_owned();
            if !path.is_empty() {
                out.push((x, y, path));
            }
        }
    }
    out
}

pub(crate) fn parse_nul_paths(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

fn read_git_blob_text(repo_root: &Path, spec: &str) -> Option<String> {
    let out = git_cmd(repo_root, true)
        .args(["show", spec])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn fallback_id_from_rel_path(rel_path: &str) -> String {
    EntryId::from_rel_path(rel_path)
}

pub(crate) fn find_deleted_md_paths_for_id(
    scope: &KbGitScope<'_>,
    target_id: &str,
) -> Result<Vec<String>, FesError> {
    let kb_prefix_posix = path_to_posix(scope.kb_prefix);
    let pathspec = if kb_prefix_posix.is_empty() {
        "."
    } else {
        kb_prefix_posix.as_str()
    };
    let raw_status = run_git_raw(
        scope.repo_root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=no",
            "--",
            pathspec,
        ],
        true,
        DEFAULT_LOCK_RETRY_BUDGET,
    )?;

    let prefix_with_slash = if kb_prefix_posix.is_empty() {
        String::new()
    } else {
        format!("{kb_prefix_posix}/")
    };
    let mut matched = Vec::new();
    for (x, y, repo_rel) in parse_porcelain_z_deleted(&raw_status) {
        let Some(rel_in_kb) = (if prefix_with_slash.is_empty() {
            Some(repo_rel.as_str())
        } else {
            repo_rel.strip_prefix(&prefix_with_slash)
        }) else {
            continue;
        };
        if !rel_in_kb.ends_with(".md")
            || rel_in_kb.starts_with(".kb/")
            || scope.handle.schema().is_non_entry_path(rel_in_kb)
        {
            continue;
        }
        let blob_raw = if scope.has_head && x != 'A' {
            read_git_blob_text(scope.repo_root, &format!("HEAD:{repo_rel}"))
                .or_else(|| read_git_blob_text(scope.repo_root, &format!(":{repo_rel}")))
        } else {
            read_git_blob_text(scope.repo_root, &format!(":{repo_rel}"))
        };
        let Some(raw) = blob_raw else {
            continue;
        };
        let fallback_id = fallback_id_from_rel_path(rel_in_kb);
        let Ok(parsed) = parse_entry_lenient(&raw, &fallback_id) else {
            continue;
        };
        let id_str = parsed
            .fields
            .get("id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&fallback_id);
        let parsed_matches =
            EntryId::parse_lenient(id_str).is_ok_and(|eid| eid.as_str() == target_id);
        if id_str == target_id || parsed_matches {
            ensure_path_within_kb(scope.kb_canon, rel_in_kb)?;
            if x == 'D' || y == 'D' {
                matched.push(repo_rel);
            }
        }
    }
    Ok(matched)
}

pub(crate) fn list_staged_diff_paths(
    repo_root: &Path,
    candidate_paths: &[String],
    has_head: bool,
) -> Result<Vec<String>, FesError> {
    let mut args = vec!["diff", "--cached", "--name-only", "-z", "--no-renames"];
    if has_head {
        args.push("HEAD");
    }
    args.push("--");
    args.extend(candidate_paths.iter().map(String::as_str));
    let raw = run_git_raw(repo_root, &args, true, DEFAULT_LOCK_RETRY_BUDGET)?;
    Ok(parse_nul_paths(&raw))
}

#[cfg(test)]
mod tests {
    use super::{is_git_lock_contention, parse_porcelain_z_deleted, run_git_raw};
    use fes2_model::ErrorCode;
    use std::process::Command;
    use std::time::Duration;
    use tempfile::TempDir;

    #[test]
    fn detects_lock_contention_and_ignores_permanent_lock_errors() {
        assert!(is_git_lock_contention(
            "fatal: Unable to create '/repo/.git/index.lock': File exists."
        ));
        assert!(is_git_lock_contention(
            "Another git process seems to be running in this repository"
        ));
        assert!(is_git_lock_contention(
            "fatal: cannot lock ref 'HEAD': Unable to create '/repo/.git/refs/heads/main.lock': File exists."
        ));
        assert!(is_git_lock_contention(
            "fatal: cannot lock ref 'HEAD': is at d3fbff1b8767783296286a63be717ca9807b5c83 but expected e9157da154c14ab0867ff1fec55b2f0e5c4e3ab1"
        ));
        assert!(!is_git_lock_contention(
            "fatal: Unable to create '/repo/.git/index.lock': Permission denied"
        ));
        assert!(!is_git_lock_contention(
            "fatal: Unable to create '/repo/.git/index.lock': No space left on device"
        ));
        assert!(!is_git_lock_contention(
            "fatal: Unable to create '/repo/.git/index.lock': Read-only file system"
        ));
        assert!(!is_git_lock_contention(
            "error: pathspec 'foo.md' did not match any file(s) known to git"
        ));
    }

    #[test]
    fn parses_porcelain_z_deleted_entries_including_spaces() {
        let raw = b" D kb/notes/old name.md\0D  kb/notes/staged.md\0M  kb/notes/live.md\0AD kb/notes/added_then_rm.md\0";
        let deleted = parse_porcelain_z_deleted(raw);
        assert_eq!(
            deleted,
            vec![
                (' ', 'D', "kb/notes/old name.md".to_owned()),
                ('D', ' ', "kb/notes/staged.md".to_owned()),
                ('A', 'D', "kb/notes/added_then_rm.md".to_owned()),
            ]
        );
    }

    #[test]
    fn persistent_index_lock_times_out_with_retryable_conflict() {
        let tmp = TempDir::new().unwrap();
        let repo = tmp.path();
        assert!(Command::new("git")
            .arg("-C")
            .arg(repo)
            .arg("init")
            .output()
            .unwrap()
            .status
            .success());
        std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
        std::fs::write(repo.join(".git").join("index.lock"), "locked").unwrap();

        let err = run_git_raw(
            repo,
            &["add", "--", "a.txt"],
            false,
            Duration::from_millis(80),
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert!(err.retryable);
        assert!(err.message.contains("timed out waiting for Git lock"));
    }
}
