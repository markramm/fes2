#![allow(clippy::unwrap_used)]

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const CLI_CUTOVER_KB_YAML: &str = r#"version: 2
name: cli_cutover
types:
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        priority: priority
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        dispatchable_states: [open]
        claimed_state: in_progress
        release_state: open
        write_through: true
        default_ttl_secs: 5400
        allow_reclaim_in_progress: true
        exclude_id_prefixes: ["epic-"]
        exclude_types: ["epic"]
        exclude_assignees: ["alice", "conductor:*", "*-conductor:*"]
        exclude_if_present: ["parked_awaiting", "human_step"]
        exclude_blocked: true
    state_machine:
      field: status
      initial: open
      settled: [done, closed]
      states: [open, in_progress, review, done, closed]
    fields:
      status: { type: select, options: [open, in_progress, review, done, closed], default: open, required: true }
      priority: { type: select, options: [critical, high, medium, low], default: medium }
      assignee: { type: text }
      parked_awaiting: { type: text }
      human_step: { type: text }
      retest_after: { type: text }
      blocked_by: { type: ref_list, target_types: [task] }
"#;

fn run_fes(kb_dir: &Path, cache_dir: &Path, args: &[&str]) -> (i32, Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(kb_dir)
        .arg("--json")
        .args(args)
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_CONFIG", cache_dir.join("nonexistent-config.toml"))
        .output()
        .unwrap();
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let val: Value = serde_json::from_str(&stdout)
        .or_else(|_| serde_json::from_str(&stderr))
        .unwrap_or_else(|_| serde_json::json!({ "raw_stdout": stdout, "raw_stderr": stderr }));
    (code, val, stderr)
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn cli_write_through_claim_git_diff_cross_cache_dir_ttl_and_release() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_a = tmp.path().join("cache-a");
    let cache_b = tmp.path().join("cache-b");
    std::fs::create_dir_all(kb_dir.join("tasks")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), CLI_CUTOVER_KB_YAML).unwrap();

    let task_md = concat!(
        "---\n",
        "id: t-git\n",
        "title: Verify write-through diff\n",
        "type: task\n",
        "# keep this comment verbatim\n",
        "status: open\n",
        "priority: high\n",
        "---\n\n",
        "Body prose stays untouched.\n"
    );
    std::fs::write(kb_dir.join("tasks/t-git.md"), task_md).unwrap();

    run_git(&kb_dir, &["init", "-q"]);
    run_git(&kb_dir, &["add", "kb.yaml", "tasks/t-git.md"]);
    run_git(&kb_dir, &["commit", "-q", "-m", "initial"]);

    // 1. Claim via CLI without --durable and without --ttl: writes status/assignee + uses 5400s TTL.
    let before = Utc::now();
    let (c1, v1, e1) = run_fes(
        &kb_dir,
        &cache_a,
        &["queue", "claim", "t-git", "--worker", "worker-cli-a"],
    );
    assert_eq!(c1, 0, "claim failed: {e1} / {v1}");
    assert_eq!(v1["action"], "claimed");
    let exp_str = v1["lease"]["expires_at"].as_str().unwrap();
    let exp_dt = DateTime::parse_from_rfc3339(exp_str)
        .unwrap()
        .with_timezone(&Utc);
    let dur = (exp_dt - before).num_seconds();
    assert!(
        (5385..=5420).contains(&dur),
        "expected kb.yaml default_ttl_secs ~5400s, got {dur}s"
    );

    // 2. Verify minimal git diff (-U0) on tasks/t-git.md (comment & body untouched!).
    let diff = run_git(&kb_dir, &["diff", "-U0", "tasks/t-git.md"]);
    assert!(diff.contains("-status: open"), "diff={diff}");
    assert!(diff.contains("+status: in_progress"), "diff={diff}");
    assert!(diff.contains("+assignee: worker-cli-a"), "diff={diff}");
    assert!(
        !diff.contains("Body prose"),
        "body should not appear in zero-context diff: {diff}"
    );
    let disk_after = std::fs::read_to_string(kb_dir.join("tasks/t-git.md")).unwrap();
    assert!(disk_after.contains("# keep this comment verbatim"));

    // 3. Second worker with a DIFFERENT FES2_CACHE_DIR is refused with exit code 4 (LEASE_HELD) naming worker-cli-a!
    let (c2, v2, _) = run_fes(
        &kb_dir,
        &cache_b,
        &["queue", "claim", "t-git", "--worker", "worker-cli-b"],
    );
    assert_eq!(c2, 4, "expected ClaimRaceLost exit code 4: {v2}");
    assert_eq!(v2["error"]["code"], "LEASE_HELD");
    assert!(
        v2["error"]["message"]
            .as_str()
            .unwrap()
            .contains("worker-cli-a"),
        "error must name holder: {v2}"
    );

    // 4. Release from cache_a restores status: open and removes assignee!
    let (c_rel, v_rel, e_rel) = run_fes(
        &kb_dir,
        &cache_a,
        &["queue", "release", "t-git", "--worker", "worker-cli-a"],
    );
    assert_eq!(c_rel, 0, "release failed: {e_rel} / {v_rel}");
    assert_eq!(v_rel["action"], "released");
    let diff_after_rel = run_git(&kb_dir, &["diff", "tasks/t-git.md"]);
    assert!(
        diff_after_rel.trim().is_empty(),
        "after release, tasks/t-git.md should return cleanly to original state; diff={diff_after_rel}"
    );

    // 5. Explicit --ttl 600 overrides kb.yaml default_ttl_secs (5400).
    let before_ovr = Utc::now();
    let (c3, v3, e3) = run_fes(
        &kb_dir,
        &cache_b,
        &[
            "queue",
            "claim",
            "t-git",
            "--worker",
            "worker-cli-b",
            "--ttl",
            "600",
        ],
    );
    assert_eq!(c3, 0, "reclaim with explicit ttl failed: {e3} / {v3}");
    let exp_ovr = DateTime::parse_from_rfc3339(v3["lease"]["expires_at"].as_str().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    let dur_ovr = (exp_ovr - before_ovr).num_seconds();
    assert!(
        (585..=620).contains(&dur_ovr),
        "expected explicit --ttl ~600s, got {dur_ovr}s"
    );
}

#[test]
fn cli_queue_ready_and_retest_due_apply_shared_declarative_exclusions() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("tasks")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), CLI_CUTOVER_KB_YAML).unwrap();

    let due_date = (Utc::now().date_naive() - Duration::days(2))
        .format("%Y-%m-%d")
        .to_string();

    let entries = [
        ("t-ok", "status: open\npriority: high\n"),
        ("epic-1", "status: open\npriority: critical\n"),
        ("t-alice", "status: open\nassignee: alice\n"),
        (
            "t-cond",
            "status: open\nassignee: research-conductor:epic\n",
        ),
        ("t-hstep", "status: open\nhuman_step: review\n"),
        ("t-hfalse", "status: open\nhuman_step: false\n"),
        (
            "r-ok",
            &format!("status: open\nretest_after: \"{due_date}\"\n"),
        ),
        (
            "r-alice",
            &format!("status: open\nassignee: alice\nretest_after: \"{due_date}\"\n"),
        ),
        (
            "r-parked",
            &format!("status: open\nparked_awaiting: client\nretest_after: \"{due_date}\"\n"),
        ),
        (
            "r-hstep",
            &format!("status: open\nhuman_step: approve\nretest_after: \"{due_date}\"\n"),
        ),
        (
            "r-blocked",
            &format!("status: open\nblocked_by: [t-ok]\nretest_after: \"{due_date}\"\n"),
        ),
    ];
    for (id, fm) in entries {
        std::fs::write(
            kb_dir.join("tasks").join(format!("{id}.md")),
            format!("---\nid: {id}\ntitle: {id}\ntype: task\n{fm}---\n\nBody.\n"),
        )
        .unwrap();
    }

    let (c_r, v_r, e_r) = run_fes(&kb_dir, &cache_dir, &["queue", "ready", "--limit", "50"]);
    assert_eq!(c_r, 0, "ready failed: {e_r}");
    let mut ready_ids: Vec<&str> = v_r["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["id"].as_str().unwrap())
        .collect();
    ready_ids.sort_unstable();
    assert_eq!(ready_ids, vec!["r-ok", "t-hfalse", "t-ok"]);

    let (c_d, v_d, e_d) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "retest-due", "--limit", "50"],
    );
    assert_eq!(c_d, 0, "retest-due failed: {e_d}");
    let due_ids: Vec<&str> = v_d["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["id"].as_str().unwrap())
        .collect();
    assert_eq!(due_ids, vec!["r-ok"]);
}
