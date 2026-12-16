use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

fn run_fes(kb_dir: &Path, cache_dir: &Path, args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("XDG_CACHE_HOME", cache_dir)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_ACTOR")
        .env_remove("FES2_AUTHOR")
        .arg("-C")
        .arg(kb_dir)
        .args(args)
        .output()
}

fn run_fes_json(
    kb_dir: &Path,
    cache_dir: &Path,
    args: &[&str],
) -> Result<serde_json::Value, String> {
    let out = run_fes(kb_dir, cache_dir, args).map_err(|e| format!("spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "fes {:?} failed ({:?}): {}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("json: {e}"))
}

fn setup_software_kb() -> Result<(TempDir, PathBuf, PathBuf), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let kb_str = kb_dir.to_string_lossy().into_owned();
    let _ = run_fes_json(
        tmp.path(),
        &cache_dir,
        &["init", &kb_str, "--name", "proj", "--template", "software"],
    )?;
    Ok((tmp, kb_dir, cache_dir))
}

fn run_git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

#[test]
fn orient_claim_race_sets_effective_status_and_loses_with_exit_4_empty_stdout() {
    let (_tmp, kb_dir, cache_dir) = setup_software_kb().unwrap();
    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "task-race",
            "--title",
            "Implement WAL claim test",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
            "--body",
            "Task details.",
        ],
    )
    .unwrap();

    let item_path = kb_dir.join("backlog").join("task-race.md");
    let before_bytes = std::fs::read(&item_path).unwrap();

    // Winner claims atomically via orient --claim
    let win = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["orient", "task-race", "--claim", "worker-a", "--ttl", "600"],
    )
    .unwrap();
    assert_eq!(win["focal_entry"]["id"], "task-race");
    // Entry file bytes untouched by WAL claim!
    assert_eq!(std::fs::read(&item_path).unwrap(), before_bytes);

    // Queue board projects in_progress while disk status stays accepted
    let board = run_fes_json(&kb_dir, &cache_dir, &["queue", "board"]).unwrap();
    assert_eq!(board["lanes"]["in_progress"][0]["id"], "task-race");
    assert_eq!(board["lanes"]["in_progress"][0]["disk_status"], "accepted");

    // Competing worker loses race -> exit code 4 + EMPTY stdout
    let loser = run_fes(
        &kb_dir,
        &cache_dir,
        &["orient", "task-race", "--claim", "worker-b"],
    )
    .unwrap();
    assert_eq!(loser.status.code(), Some(4));
    assert!(
        loser.stdout.is_empty(),
        "claim race loser must emit zero stdout"
    );
}

#[test]
fn queue_ready_respects_proposed_blockers_leases_and_pulse() {
    let (_tmp, kb_dir, cache_dir) = setup_software_kb().unwrap();
    for (id, status, prio, blocker) in [
        ("t-prop", "proposed", "critical", None),
        ("t-dep", "accepted", "medium", None),
        ("t-blocked", "accepted", "high", Some("t-dep")),
    ] {
        let mut args = vec![
            "create",
            "-t",
            "backlog_item",
            "--id",
            id,
            "--title",
            id,
            "-f",
            "kind=feature",
            "-f",
            if status == "proposed" {
                "status=proposed"
            } else {
                "status=accepted"
            },
            "-f",
            match prio {
                "critical" => "priority=critical",
                "high" => "priority=high",
                _ => "priority=medium",
            },
        ];
        let blk_kv = blocker.map(|b| format!("blocked_by={b}"));
        if let Some(kv) = &blk_kv {
            args.push("-f");
            args.push(kv);
        }
        run_fes_json(&kb_dir, &cache_dir, &args).unwrap();
    }

    // Proposed and blocked items stay out of ready; t-dep is ready
    let r1 = run_fes_json(&kb_dir, &cache_dir, &["queue", "ready"]).unwrap();
    assert_eq!(r1["total_ready"], 1);
    assert_eq!(r1["items"][0]["id"], "t-dep");

    // Claim + heartbeat + log + submit works; even after release/submit t-dep goes to review -> done
    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-dep", "--worker", "agent-1"],
    )
    .unwrap();
    let hb = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "heartbeat",
            "t-dep",
            "--worker",
            "agent-1",
            "--ttl",
            "900",
        ],
    )
    .unwrap();
    assert_eq!(hb["action"], "heartbeat");

    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["meta", "log", "t-dep", "--note", "Implemented fix"],
    )
    .unwrap();
    let sub = run_fes_json(&kb_dir, &cache_dir, &["queue", "submit", "t-dep"]).unwrap();
    assert_eq!(sub["action"], "transition:review");
    assert!(sub["lease"].is_null());

    // Mark t-dep done -> t-blocked automatically becomes ready
    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["queue", "transition", "t-dep", "done"],
    )
    .unwrap();
    let r2 = run_fes_json(&kb_dir, &cache_dir, &["queue", "ready"]).unwrap();
    assert_eq!(r2["total_ready"], 1);
    assert_eq!(r2["items"][0]["id"], "t-blocked");

    // Pulse surfaces proposed items + recent meta activity
    let pulse = run_fes_json(&kb_dir, &cache_dir, &["queue", "pulse"]).unwrap();
    assert_eq!(pulse["proposed"].as_array().unwrap().len(), 1);
    assert_eq!(pulse["proposed"][0]["id"], "t-prop");
    assert!(!pulse["recent_meta"].as_array().unwrap().is_empty());
}

#[test]
fn path_scoped_commit_preserves_unrelated_staged_files() {
    let (tmp, kb_dir, cache_dir) = setup_software_kb().unwrap();
    let repo = tmp.path();
    run_git(repo, &["init"]).unwrap();
    run_git(repo, &["config", "user.name", "FeS2 Test"]).unwrap();
    run_git(repo, &["config", "user.email", "test@fes2.local"]).unwrap();
    std::fs::write(repo.join("README.md"), "init\n").unwrap();
    run_git(repo, &["add", "README.md", "kb/kb.yaml"]).unwrap();
    run_git(repo, &["commit", "-m", "initial"]).unwrap();

    // Stage an unrelated file that must stay untouched in the index
    std::fs::write(repo.join("other.txt"), "unrelated work\n").unwrap();
    run_git(repo, &["add", "other.txt"]).unwrap();

    // Create an entry and attach a meta verification record
    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "scoped-note",
            "--title",
            "Scoped",
            "--body",
            "Body.",
        ],
    )
    .unwrap();
    let _ = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["meta", "verify", "scoped-note", "--note", "Confirmed"],
    )
    .unwrap();

    let committed = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["commit", "scoped-note", "-m", "Add scoped-note and meta"],
    )
    .unwrap();
    assert_eq!(committed["dry_run"], false);
    assert!(committed["commit_sha"].as_str().is_some());

    let head_files = run_git(repo, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert!(head_files.contains("kb/notes/scoped-note.md"));
    assert!(head_files.contains("kb/.kb/meta/scoped-note.jsonl"));
    assert!(!head_files.contains("other.txt"));

    let status = run_git(repo, &["status", "--porcelain"]).unwrap();
    assert!(status.contains("A  other.txt"), "got status: {status}");
}
