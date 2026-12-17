#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(kb_dir: &Path, cache_dir: &Path, args: &[&str]) -> (i32, Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_FORMAT", "json")
        .env_remove("FES2_ACTOR")
        .env_remove("FES2_AUTHOR")
        .arg("-C")
        .arg(kb_dir)
        .args(args)
        .output()
        .unwrap();
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = if !stdout.trim().is_empty() {
        serde_json::from_str(&stdout).unwrap_or(Value::Null)
    } else if !stderr.trim().is_empty() {
        serde_json::from_str(&stderr).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    (code, val, stderr)
}

fn setup_sw_kb() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let (code, _, err) = run_fes(
        tmp.path(),
        &cache_dir,
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "proj",
            "--template",
            "software",
        ],
    );
    assert_eq!(code, 0, "init failed: {err}");
    (tmp, kb_dir, cache_dir)
}

fn create_backlog(kb_dir: &Path, cache_dir: &Path, id: &str) {
    let (code, _, err) = run_fes(
        kb_dir,
        cache_dir,
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            id,
            "--title",
            &format!("Task {id}"),
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
        ],
    );
    assert_eq!(code, 0, "create {id} failed: {err}");
}

#[cfg(unix)]
#[test]
fn cli_readonly_cache_dir_fails_closed_with_io_error() {
    use std::os::unix::fs::PermissionsExt;

    let (tmp, kb_dir, _good_cache) = setup_sw_kb();
    let ro_cache = tmp.path().join("ro-cache");
    std::fs::create_dir_all(&ro_cache).unwrap();
    std::fs::set_permissions(&ro_cache, std::fs::Permissions::from_mode(0o555)).unwrap();

    struct RestorePerm(PathBuf);
    impl Drop for RestorePerm {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }
    let _guard = RestorePerm(ro_cache.clone());

    // Skip assertion if running as uid 0 (root bypasses 0o555 DAC bits)
    if std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(ro_cache.join(".probe-root"))
        .is_ok()
    {
        return;
    }

    let (code, val, _) = run_fes(&kb_dir, &ro_cache, &["queue", "ready"]);
    assert_eq!(code, 3);
    assert_eq!(val["error"]["code"], "IO_ERROR");
    let combined = format!(
        "{} {}",
        val["error"]["message"].as_str().unwrap_or(""),
        val["error"]["suggestion"].as_str().unwrap_or("")
    );
    assert!(
        combined.contains("FES2_CACHE_DIR"),
        "expected FES2_CACHE_DIR hint, got: {combined}"
    );
}

fn assert_cli_durable_post_wipe_lifecycle(kb_dir: &Path, cache_dir: &Path) {
    std::fs::remove_dir_all(cache_dir).unwrap();
    let (c_ready, v_ready, _) = run_fes(kb_dir, cache_dir, &["queue", "ready"]);
    assert_eq!(c_ready, 0);
    let ids: Vec<&str> = v_ready["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert!(!ids.contains(&"t-dur"));

    let (c_re, v_re, _) = run_fes(
        kb_dir,
        cache_dir,
        &["queue", "claim", "t-dur", "--worker", "w1", "--durable"],
    );
    assert_eq!(c_re, 0);
    assert_eq!(v_re["action"], "renewed");

    // Wipe again and test rival refusal + --force restoration
    std::fs::remove_dir_all(cache_dir).unwrap();
    for args in [
        vec!["queue", "release", "t-dur", "--worker", "w2"],
        vec!["queue", "transition", "t-dur", "review", "--worker", "w2"],
        vec![
            "queue",
            "park",
            "t-dur",
            "--awaiting",
            "ops",
            "--worker",
            "w2",
        ],
        vec!["queue", "submit", "t-dur", "--worker", "w2"],
    ] {
        let (code, val, _) = run_fes(kb_dir, cache_dir, &args);
        assert_eq!(code, 4, "expected exit 4 for {args:?}, got {val}");
        assert_eq!(val["error"]["code"], "LEASE_HELD");
    }

    let (c_fr, v_fr, _) = run_fes(
        kb_dir,
        cache_dir,
        &["queue", "release", "t-dur", "--worker", "w2", "--force"],
    );
    assert_eq!(c_fr, 0);
    assert_eq!(v_fr["action"], "released");
    let (_, v_ready2, _) = run_fes(kb_dir, cache_dir, &["queue", "ready"]);
    let ids2: Vec<&str> = v_ready2["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert!(ids2.contains(&"t-dur"));
}

#[test]
fn cli_enforces_non_holder_refusal_and_force_across_submit_heartbeat_transition_park_and_durable() {
    let (_tmp, kb_dir, cache_dir) = setup_sw_kb();
    for id in ["t-hb", "t-tr", "t-park", "t-sub", "t-dur"] {
        create_backlog(&kb_dir, &cache_dir, id);
        let args: Vec<&str> = if id == "t-dur" {
            vec!["queue", "claim", id, "--worker", "w1", "--durable"]
        } else {
            vec!["queue", "claim", id, "--worker", "w1"]
        };
        assert_eq!(run_fes(&kb_dir, &cache_dir, &args).0, 0);
    }

    // Heartbeat: rival fails with exit 4 (LEASE_HELD), owner succeeds
    let (c_hb_bad, v_hb_bad, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "heartbeat", "t-hb", "--worker", "w2"],
    );
    assert_eq!(c_hb_bad, 4);
    assert_eq!(v_hb_bad["error"]["code"], "LEASE_HELD");
    let (c_hb_ok, v_hb_ok, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "heartbeat",
            "t-hb",
            "--worker",
            "w1",
            "--ttl",
            "900",
        ],
    );
    assert_eq!(c_hb_ok, 0);
    assert_eq!(v_hb_ok["action"], "heartbeat");

    // Submit: rival fails with exit 4 (LEASE_HELD), rival --force succeeds
    let (c_sub_bad, v_sub_bad, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue", "submit", "t-sub", "--worker", "w2", "--note", "hijack",
        ],
    );
    assert_eq!(c_sub_bad, 4);
    assert_eq!(v_sub_bad["error"]["code"], "LEASE_HELD");
    let (c_sub_f, v_sub_f, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue", "submit", "t-sub", "--worker", "w2", "--force", "--note", "override",
        ],
    );
    assert_eq!(c_sub_f, 0);
    assert_eq!(v_sub_f["action"], "transition:review");

    // Transition & Park --force overrides on WAL leases
    let (c_tr_f, v_tr_f, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "transition",
            "t-tr",
            "review",
            "--worker",
            "w2",
            "--force",
        ],
    );
    assert_eq!(c_tr_f, 0);
    assert_eq!(v_tr_f["action"], "transition:review");
    let (c_pk_f, _, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "park",
            "t-park",
            "--awaiting",
            "ops",
            "--worker",
            "w2",
            "--force",
        ],
    );
    assert_eq!(c_pk_f, 0);

    assert_cli_durable_post_wipe_lifecycle(&kb_dir, &cache_dir);
}

const CLI_GATED_YAML: &str = r#"version: 2
name: cli_gated
relations:
  blocked_by: { inverse: blocks }
orient_profiles:
  dev:
    budget_words: 1500
    sections:
      - { name: focal, source: entry, id: "{id}" }
types:
  adr:
    default_path: "adrs/{id}.md"
    fields:
      status: { type: select, options: [proposed, accepted], default: proposed }
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        board:
          gates:
            ready: [no_unresolved_blockers, "has_section:Acceptance Criteria"]
    state_machine:
      field: status
      initial: proposed
      settled: [done]
      states: [proposed, accepted, in_progress, done]
    fields:
      status: { type: select, options: [proposed, accepted, in_progress, done], default: proposed, required: true }
      blocked_by: { type: ref_list, target_types: [task], inverse: blocks }
      parked_awaiting: { type: text }
"#;

#[test]
fn cli_enforces_protocol_not_bound_adr_and_readiness_gates_on_claim_and_orient() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), CLI_GATED_YAML).unwrap();

    for args in [
        vec!["create", "-t", "adr", "--id", "adr-1", "--title", "ADR 1"],
        vec![
            "create",
            "-t",
            "task",
            "--id",
            "t-prop",
            "--title",
            "Prop",
            "-f",
            "status=proposed",
            "--body",
            "## Acceptance Criteria\n- ok",
        ],
        vec![
            "create",
            "-t",
            "task",
            "--id",
            "t-parked",
            "--title",
            "Parked",
            "-f",
            "status=accepted",
            "-f",
            "parked_awaiting=ops",
            "--body",
            "## Acceptance Criteria\n- ok",
        ],
        vec![
            "create",
            "-t",
            "task",
            "--id",
            "t-blocked",
            "--title",
            "Blocked",
            "-f",
            "status=accepted",
            "-f",
            "blocked_by=[\"t-prop\"]",
            "--body",
            "## Acceptance Criteria\n- ok",
        ],
        vec![
            "create",
            "-t",
            "task",
            "--id",
            "t-nosec",
            "--title",
            "NoSec",
            "-f",
            "status=accepted",
            "--body",
            "Missing heading.",
        ],
    ] {
        let (code, _, err) = run_fes(&kb_dir, &cache_dir, &args);
        assert_eq!(code, 0, "create failed for {args:?}: {err}");
    }

    for (id, expected) in [
        ("adr-1", "PROTOCOL_NOT_BOUND"),
        ("t-parked", "VALIDATION_FAILED"),
        ("t-blocked", "VALIDATION_FAILED"),
        ("t-nosec", "VALIDATION_FAILED"),
    ] {
        let (c1, v1, _) = run_fes(
            &kb_dir,
            &cache_dir,
            &["queue", "claim", id, "--worker", "w1"],
        );
        assert_eq!(c1, 1);
        assert_eq!(v1["error"]["code"], expected);

        let (c2, v2, _) = run_fes(&kb_dir, &cache_dir, &["orient", id, "--claim", "w1"]);
        assert_eq!(c2, 1);
        assert_eq!(v2["error"]["code"], expected);

        let (c3, v3, _) = run_fes(&kb_dir, &cache_dir, &["orient", "dev", id, "--claim", "w1"]);
        assert_eq!(c3, 1);
        assert_eq!(v3["error"]["code"], expected);
    }
}

#[test]
fn cli_help_documents_durable_force_and_worker_flags() {
    let cases: &[(&[&str], &[&str])] = &[
        (&["queue", "claim", "--help"], &["--durable", "--worker"]),
        (
            &["queue", "pull-next", "--help"],
            &["--durable", "--worker"],
        ),
        (&["queue", "release", "--help"], &["--force", "--worker"]),
        (&["queue", "transition", "--help"], &["--force", "--worker"]),
        (&["queue", "park", "--help"], &["--force", "--worker"]),
        (&["queue", "submit", "--help"], &["--force", "--worker"]),
        (&["orient", "--help"], &["--claim", "--durable"]),
    ];
    for (args, expected_flags) in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_fes"))
            .args(*args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "help failed for {args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        for flag in *expected_flags {
            assert!(
                text.contains(flag),
                "expected {flag} in `fes {}` help:\n{text}",
                args.join(" ")
            );
        }
    }
}

#[test]
fn mcp_queue_act_and_orient_enforce_owner_force_durable_and_schema_docs() {
    let (_tmp, kb_dir, cache_dir) = setup_sw_kb();
    for id in ["m-tr", "m-park", "m-sub", "m-pull"] {
        create_backlog(&kb_dir, &cache_dir, id);
    }
    for id in ["m-tr", "m-park", "m-sub"] {
        assert_eq!(
            run_fes(
                &kb_dir,
                &cache_dir,
                &["queue", "claim", id, "--worker", "w1"]
            )
            .0,
            0
        );
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", &cache_dir)
        .arg("-C")
        .arg(&kb_dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_orient","arguments":{"id":"m-pull","claim_durable":true}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"heartbeat","id":"m-tr","worker_id":"w2"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"transition","id":"m-tr","to_status":"review","worker_id":"w2"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"park","id":"m-park","awaiting":"ops","worker_id":"w2"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"submit","id":"m-sub","worker_id":"w2"}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"transition","id":"m-tr","to_status":"review","worker_id":"w2","force":true}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"park","id":"m-park","awaiting":"ops","worker_id":"w2","force":true}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"submit","id":"m-sub","worker_id":"w2","force":true}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"pull_next","worker_id":"w-mcp","durable":true}}}),
        ];
        for r in reqs {
            writeln!(sin, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 10);

    let tools = lines[0]["result"]["tools"].as_array().unwrap();
    let queue_act = tools.iter().find(|t| t["name"] == "queue_act").unwrap();
    let worker_desc = queue_act["inputSchema"]["properties"]["worker_id"]["description"]
        .as_str()
        .unwrap();
    assert!(worker_desc.contains("transition") && worker_desc.contains("park"));

    assert_eq!(lines[1]["result"]["isError"], true);
    assert!(lines[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("INVALID_ARGUMENT"));

    for (idx, line) in lines.iter().enumerate().skip(2).take(4) {
        assert_eq!(line["result"]["isError"], true, "req {}", idx + 1);
        assert!(line["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("LEASE_HELD"));
    }
    for (idx, line) in lines.iter().enumerate().skip(6).take(3) {
        assert_eq!(line["result"]["isError"], false, "req {}", idx + 1);
    }
    assert_eq!(lines[9]["result"]["isError"], false);
    assert_eq!(lines[9]["result"]["structuredContent"]["claimed"], true);
    assert_eq!(
        lines[9]["result"]["structuredContent"]["item"]["id"],
        "m-pull"
    );
    assert_eq!(
        lines[9]["result"]["structuredContent"]["item"]["disk_status"],
        "in_progress"
    );
}
