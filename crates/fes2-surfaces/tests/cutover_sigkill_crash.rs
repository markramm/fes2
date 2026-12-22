#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::common;

use common::TestCache;
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn run_fes_ok(cache: &TestCache, cwd: &Path, args: &[&str], stdin_data: Option<&str>) -> Value {
    let mut cmd = cache.fes_command(env!("CARGO_BIN_EXE_fes"), cwd);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_data {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "args={args:?} stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn spawn_and_sigkill(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
    kill_after: Duration,
) {
    let mut cmd = cache.fes_command(env!("CARGO_BIN_EXE_fes"), cwd);
    cmd.args(args).stdout(Stdio::null()).stderr(Stdio::null());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data.as_bytes());
        }
    }
    if !kill_after.is_zero() {
        thread::sleep(kill_after);
    }
    // On Unix, Child::kill() sends SIGKILL directly.
    let _ = child.kill();
    let _ = child.wait();
}

fn assert_git_has_no_temp_or_journal_files(repo: &Path, iter: usize) {
    let status = run_git(repo, &["status", "--porcelain"]);
    for line in status.lines() {
        assert!(
            !line.contains(".fes2-tmp-")
                && !line.contains(".fes2-asset-tmp-")
                && !line.contains(".kb/.tmp")
                && !line.contains(".kb/.pending-delete"),
            "iter {iter}: git status exposed leftover temp/journal file: {line}\nfull status:\n{status}"
        );
    }
}

fn sigkill_create_iter(cache: &TestCache, kb_dir: &Path, iter: usize, delay: Duration) {
    let id = format!("created-{iter}");
    let title = format!("Created {iter}");
    let body = format!("Deterministic body payload for iteration {iter}.");
    let target_path = kb_dir.join(format!("notes/{id}.md"));
    let expected_new =
        format!("---\nid: {id}\ntitle: {title}\ntype: note\n---\n\n# {title}\n\n{body}\n");

    spawn_and_sigkill(
        cache,
        kb_dir,
        &[
            "--json", "create", "--id", &id, "--title", &title, "--body", &body,
        ],
        None,
        delay,
    );

    if target_path.exists() {
        let disk = std::fs::read_to_string(&target_path).unwrap();
        assert_eq!(
            disk, expected_new,
            "iter {iter} (create): torn/corrupt file on disk!"
        );
    }
}

fn sigkill_patch_iter(
    cache: &TestCache,
    kb_dir: &Path,
    steady_path: &Path,
    iter: usize,
    delay: Duration,
) {
    let old_bytes = std::fs::read(steady_path).unwrap();
    let got = run_fes_ok(cache, kb_dir, &["--json", "get", "steady-1"], None);
    let hash = got["content_hash"].as_str().unwrap().to_owned();
    let new_body = format!("\n# Steady Entry\n\nReplaced body iteration {iter} with payload.\n");
    let dry = run_fes_ok(
        cache,
        kb_dir,
        &[
            "--json",
            "patch",
            "steady-1",
            "--expect-hash",
            &hash,
            "--replace-body",
            "-",
            "--dry-run",
        ],
        Some(&new_body),
    );
    assert_eq!(dry["dry_run"], true);
    let old_str = String::from_utf8(old_bytes.clone()).unwrap();
    let fm_end = old_str.find("\n---\n").unwrap() + "\n---\n".len();
    let expected_new_bytes = format!("{}{new_body}", &old_str[..fm_end]).into_bytes();

    spawn_and_sigkill(
        cache,
        kb_dir,
        &[
            "--json",
            "patch",
            "steady-1",
            "--expect-hash",
            &hash,
            "--replace-body",
            "-",
        ],
        Some(&new_body),
        delay,
    );

    let after_bytes = std::fs::read(steady_path).unwrap();
    assert!(
        after_bytes == old_bytes || after_bytes == expected_new_bytes,
        "iter {iter} (patch): torn/corrupt bytes on disk!\nactual={:?}",
        String::from_utf8_lossy(&after_bytes)
    );
}

fn sigkill_delete_iter(cache: &TestCache, kb_dir: &Path, iter: usize, delay: Duration) {
    let id = format!("ephemeral-{iter}");
    let created = run_fes_ok(
        cache,
        kb_dir,
        &[
            "--json",
            "create",
            "--id",
            &id,
            "--title",
            &format!("Ephemeral {iter}"),
            "--body",
            "To be deleted under SIGKILL.",
        ],
        None,
    );
    let hash = created["content_hash"].as_str().unwrap().to_owned();
    let target_path = kb_dir.join(format!("notes/{id}.md"));
    let old_bytes = std::fs::read(&target_path).unwrap();

    spawn_and_sigkill(
        cache,
        kb_dir,
        &["--json", "delete", &id, "--expect-hash", &hash],
        None,
        delay,
    );

    if target_path.exists() {
        let disk = std::fs::read(&target_path).unwrap();
        assert_eq!(
            disk, old_bytes,
            "iter {iter} (delete): torn/corrupt file on disk!"
        );
    }

    run_fes_ok(cache, kb_dir, &["--json", "sync"], None);
    if !target_path.exists() {
        let meta_path = kb_dir.join(format!(".kb/meta/{id}.jsonl"));
        assert!(
            meta_path.is_file(),
            "iter {iter} (delete): tombstone meta missing after recovery!"
        );
        let meta_raw = std::fs::read_to_string(&meta_path).unwrap();
        assert!(
            meta_raw.contains("\"tombstone\":true"),
            "iter {iter} (delete): tombstone marker missing in {meta_raw}"
        );
    }
}

#[test]
fn sigkill_mid_write_100_iterations_never_tears_files_or_dirties_git_and_index_recovers() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();

    run_fes_ok(
        &cache,
        &repo,
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "crash-kb",
        ],
        None,
    );
    run_fes_ok(
        &cache,
        &kb_dir,
        &[
            "--json",
            "create",
            "--id",
            "steady-1",
            "--title",
            "Steady Entry",
            "--body",
            "Initial steady body.",
        ],
        None,
    );

    run_git(&repo, &["init"]);
    run_git(&repo, &["config", "user.name", "FeS2 Crash Test"]);
    run_git(&repo, &["config", "user.email", "crash@fes2.local"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "initial"]);

    // Calibrate single-command duration so SIGKILL sweeps across the write/fsync/rename window.
    let t0 = Instant::now();
    run_fes_ok(
        &cache,
        &kb_dir,
        &["--json", "patch", "steady-1", "--set", "summary=calibrated"],
        None,
    );
    let op_us = t0.elapsed().as_micros().clamp(2_000, 60_000) as u64;
    let steady_path = kb_dir.join("notes/steady-1.md");

    for iter in 0..100usize {
        let delay = Duration::from_micros((op_us * ((iter % 20) as u64)) / 20);
        match iter % 3 {
            0 => sigkill_create_iter(&cache, &kb_dir, iter, delay),
            1 => sigkill_patch_iter(&cache, &kb_dir, &steady_path, iter, delay),
            _ => sigkill_delete_iter(&cache, &kb_dir, iter, delay),
        }

        assert_git_has_no_temp_or_journal_files(&repo, iter);
        run_fes_ok(&cache, &kb_dir, &["--json", "sync"], None);
        let q = run_fes_ok(
            &cache,
            &kb_dir,
            &["--json", "query", "--limit", "200"],
            None,
        );
        assert!(
            q["total"].as_u64().unwrap() >= 1,
            "iter {iter}: steady-1 must remain queryable after recovery"
        );
    }
}
