#![allow(clippy::unwrap_used, clippy::panic)]

use crate::common::Fes;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

struct Repo {
    tmp: TempDir,
    kb: PathBuf,
    linked_kb: PathBuf,
}

fn git(cwd: &Path, args: &[&str]) {
    let ok = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
}

fn fes(repo: &Repo, kb: &Path, args: &[&str]) -> (i32, String, String) {
    Fes::kb(kb)
        .args(args)
        .cache(repo.tmp.path().join("cache"))
        .text()
}

/// A repository with one ticket, checked out twice, claimed by `w1` from the main checkout.
fn claimed_repo() -> Repo {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("repo");
    let kb = root.join("kb");
    std::fs::create_dir_all(&kb).unwrap();
    let repo = Repo {
        linked_kb: tmp.path().join("linked/kb"),
        kb: kb.clone(),
        tmp,
    };
    for args in [
        &["init", ".", "--name", "eng", "--template", "software"][..],
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "t-1",
            "--title",
            "T",
            "--body",
            "B",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
        ][..],
    ] {
        let (code, _, err) = fes(&repo, &kb, args);
        assert_eq!(code, 0, "{args:?}: {err}");
    }
    git(&root, &["init"]);
    git(&root, &["add", "kb"]);
    git(&root, &["commit", "-m", "seed"]);
    git(&root, &["worktree", "add", "-b", "two", "../linked"]);
    let (code, _, err) = fes(&repo, &kb, &["queue", "claim", "t-1", "--worker", "w1"]);
    assert_eq!(code, 0, "{err}");
    repo
}

fn ticket(kb: &Path) -> PathBuf {
    let mut dirs = vec![kb.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.file_name().unwrap() == "t-1.md" {
                return path;
            }
        }
    }
    panic!("t-1.md not found");
}

/// Zero minutes flags any lease whose last activity is not in the future.
fn flagged(repo: &Repo) -> usize {
    let (code, out, err) = fes(repo, &repo.kb, &["pulse", "--stale-mins", "0", "--json"]);
    assert_eq!(code, 0, "{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    report["flagged_leases"].as_array().map_or(0, Vec::len)
}

fn touch_in_future(path: &Path) {
    std::fs::File::options()
        .append(true)
        .open(path)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(600))
        .unwrap();
}

#[test]
fn an_entry_edit_counts_as_lease_activity() {
    let repo = claimed_repo();
    assert_eq!(flagged(&repo), 1, "a silent holder is stale");
    touch_in_future(&ticket(&repo.kb));
    assert_eq!(flagged(&repo), 0);
}

#[test]
fn work_in_another_worktree_counts_as_lease_activity() {
    let repo = claimed_repo();
    touch_in_future(&ticket(&repo.linked_kb));
    assert_eq!(flagged(&repo), 0, "entry edit in the linked worktree");

    let repo = claimed_repo();
    let ts = (chrono::Utc::now() + chrono::Duration::minutes(10)).to_rfc3339();
    let meta = repo.linked_kb.join(".kb/meta");
    std::fs::create_dir_all(&meta).unwrap();
    let record = |author: &str| {
        format!(
            r#"{{"id":"m-1","ts":"{ts}","author":"{author}","kind":"comment","target":"entry","note":"n"}}"#
        ) + "\n"
    };
    std::fs::write(meta.join("t-1.jsonl"), record("someone-else")).unwrap();
    assert_eq!(
        flagged(&repo),
        1,
        "another author's record is not the holder's"
    );
    std::fs::write(meta.join("t-1.jsonl"), record("w1")).unwrap();
    assert_eq!(
        flagged(&repo),
        0,
        "record by the holder in the linked worktree"
    );
}

#[test]
fn out_of_range_thresholds_are_usage_errors() {
    let repo = claimed_repo();
    for flag in ["--stale-mins", "--expiring-mins"] {
        for value in ["99999999999999999", "18446744073709551615"] {
            let (code, _, err) = fes(&repo, &repo.kb, &["pulse", flag, value]);
            assert_eq!(code, 2, "{flag} {value}: {err}");
        }
    }
}
