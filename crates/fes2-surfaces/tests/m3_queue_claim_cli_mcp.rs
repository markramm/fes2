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

#[test]
fn unwritable_cache_dir_fails_closed_without_tmp_fallback() {
    let (tmp, kb_dir, _cache_dir) = setup_sw_kb();

    // 1. Regular file at FES2_CACHE_DIR (always unwritable as a directory on all OSes / even root)
    let blocker_file = tmp.path().join("not-a-dir");
    std::fs::write(&blocker_file, "blocker").unwrap();

    let out_env = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", &blocker_file)
        .env("FES2_FORMAT", "json")
        .arg("-C")
        .arg(&kb_dir)
        .args(["health"])
        .output()
        .unwrap();
    assert_eq!(out_env.status.code(), Some(3));
    let err_env: Value = serde_json::from_slice(&out_env.stderr).unwrap();
    assert_eq!(err_env["error"]["code"], "IO_ERROR");
    let combined_env = format!(
        "{} {}",
        err_env["error"]["message"].as_str().unwrap_or(""),
        err_env["error"]["suggestion"].as_str().unwrap_or("")
    );
    assert!(
        combined_env.contains("FES2_CACHE_DIR"),
        "expected FES2_CACHE_DIR hint, got: {combined_env}"
    );

    // 2. Unwritable XDG_CACHE_HOME fails closed (does NOT fall back to HOME or /tmp/fes2-cache)
    let fake_home = tmp.path().join("writable-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let out_xdg = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_DENY_DEFAULT_CACHE")
        .env_remove("FES2_CACHE_DIR")
        .env("XDG_CACHE_HOME", &blocker_file)
        .env("HOME", &fake_home)
        .env("FES2_FORMAT", "json")
        .arg("-C")
        .arg(&kb_dir)
        .args(["queue", "ready"])
        .output()
        .unwrap();
    assert_eq!(out_xdg.status.code(), Some(3));
    let err_xdg: Value = serde_json::from_slice(&out_xdg.stderr).unwrap();
    assert_eq!(err_xdg["error"]["code"], "IO_ERROR");
    assert!(
        !fake_home.join(".cache").join("fes2").exists(),
        "must not silently fall through from unwritable XDG_CACHE_HOME to HOME"
    );

    // 3. Unwritable HOME/.cache fails closed when FES2_CACHE_DIR & XDG_CACHE_HOME are unset
    let ro_home = tmp.path().join("ro-home");
    std::fs::create_dir_all(&ro_home).unwrap();
    std::fs::write(ro_home.join(".cache"), "file-blocking-cache-dir").unwrap();
    let out_home = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env_remove("FES2_DENY_DEFAULT_CACHE")
        .env_remove("FES2_CACHE_DIR")
        .env_remove("XDG_CACHE_HOME")
        .env("HOME", &ro_home)
        .env("FES2_FORMAT", "json")
        .arg("-C")
        .arg(&kb_dir)
        .args(["health"])
        .output()
        .unwrap();
    assert_eq!(out_home.status.code(), Some(3));
    let err_home: Value = serde_json::from_slice(&out_home.stderr).unwrap();
    assert_eq!(err_home["error"]["code"], "IO_ERROR");
    assert!(err_home["error"]["suggestion"]
        .as_str()
        .unwrap_or("")
        .contains("FES2_CACHE_DIR"));
}

#[test]
fn cli_enforces_protocol_not_bound_and_claim_gates() {
    let (_tmp, kb_dir, cache_dir) = setup_sw_kb();

    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["create", "-t", "note", "--id", "n1", "--title", "Note 1"]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                "t-done",
                "--title",
                "Done task",
                "-f",
                "kind=feature",
                "-f",
                "status=done",
            ]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                "t-live",
                "--title",
                "Live task",
                "-f",
                "kind=feature",
                "-f",
                "status=accepted",
            ]
        )
        .0,
        0
    );

    let (c_note, v_note, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "n1", "--worker", "w1"],
    );
    assert_eq!(c_note, 1);
    assert_eq!(v_note["error"]["code"], "PROTOCOL_NOT_BOUND");

    let (c_onote, v_onote, _) = run_fes(&kb_dir, &cache_dir, &["orient", "n1", "--claim", "w1"]);
    assert_eq!(c_onote, 1);
    assert_eq!(v_onote["error"]["code"], "PROTOCOL_NOT_BOUND");

    let (c_done, v_done, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-done", "--worker", "w1"],
    );
    assert_eq!(c_done, 1);
    assert_eq!(v_done["error"]["code"], "TRANSITION_DENIED");

    let (c_odone, v_odone, _) =
        run_fes(&kb_dir, &cache_dir, &["orient", "t-done", "--claim", "w1"]);
    assert_eq!(c_odone, 1);
    assert_eq!(v_odone["error"]["code"], "TRANSITION_DENIED");

    let (c_bad_dur, v_bad_dur, _) =
        run_fes(&kb_dir, &cache_dir, &["orient", "t-live", "--durable"]);
    assert_eq!(c_bad_dur, 2);
    assert_eq!(v_bad_dur["error"]["code"], "INVALID_ARGUMENT");
}

#[test]
fn cli_enforces_owner_force_idempotent_reclaim_and_durable_claims() {
    let (_tmp, kb_dir, cache_dir) = setup_sw_kb();
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                "t-live",
                "--title",
                "Live task",
                "-f",
                "kind=feature",
                "-f",
                "status=accepted",
            ]
        )
        .0,
        0
    );

    let (c1, v1, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-live", "--worker", "w1"],
    );
    assert_eq!(c1, 0);
    assert_eq!(v1["action"], "claimed");

    let (c2, v2, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-live", "--worker", "w1"],
    );
    assert_eq!(c2, 0);
    assert_eq!(v2["action"], "renewed");

    let (c_rival_rel, v_rival_rel, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "release", "t-live", "--worker", "w2"],
    );
    assert_eq!(c_rival_rel, 4);
    assert_eq!(v_rival_rel["error"]["code"], "LEASE_HELD");

    let (c_rival_tr, v_rival_tr, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "transition", "t-live", "review", "--worker", "w2"],
    );
    assert_eq!(c_rival_tr, 4);
    assert_eq!(v_rival_tr["error"]["code"], "LEASE_HELD");

    let (c_rival_park, v_rival_park, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "park",
            "t-live",
            "--awaiting",
            "ops",
            "--worker",
            "w2",
        ],
    );
    assert_eq!(c_rival_park, 4);
    assert_eq!(v_rival_park["error"]["code"], "LEASE_HELD");

    let (c_force_rel, v_force_rel, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "release", "t-live", "--worker", "w2", "--force"],
    );
    assert_eq!(c_force_rel, 0);
    assert_eq!(v_force_rel["action"], "released");

    let (c_dur, v_dur, e_dur) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-live", "--worker", "w-git", "--durable"],
    );
    assert_eq!(c_dur, 0, "durable claim failed: {e_dur}");
    assert_eq!(v_dur["action"], "claimed");

    std::fs::remove_dir_all(&cache_dir).unwrap();
    let (c_after_rival, v_after_rival, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-live", "--worker", "w-other"],
    );
    assert_eq!(c_after_rival, 4);
    assert_eq!(v_after_rival["error"]["code"], "LEASE_HELD");

    let (c_after_rel, v_after_rel, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "release", "t-live", "--worker", "w-git"],
    );
    assert_eq!(c_after_rel, 0);
    assert_eq!(v_after_rel["action"], "released");
}

#[test]
fn mcp_preserves_15_tools_and_supports_protocol_not_bound_force_and_durable() {
    let (_tmp, kb_dir, cache_dir) = setup_sw_kb();
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["create", "-t", "note", "--id", "n-mcp", "--title", "Note"]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                "t-mcp",
                "--title",
                "MCP task",
                "-f",
                "kind=feature",
                "-f",
                "status=accepted",
            ]
        )
        .0,
        0
    );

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
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"claim","id":"n-mcp","worker_id":"w1"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"claim","id":"t-mcp","worker_id":"w1","durable":true}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"release","id":"t-mcp","worker_id":"w2"}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"release","id":"t-mcp","worker_id":"w2","force":true}}}),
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
    assert_eq!(lines.len(), 5);

    let tools = lines[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "ADR-0003 requires strictly 15 MCP tools");
    let queue_act = tools.iter().find(|t| t["name"] == "queue_act").unwrap();
    assert!(queue_act["inputSchema"]["properties"]["force"].is_object());
    assert!(queue_act["inputSchema"]["properties"]["durable"].is_object());
    let kb_orient = tools.iter().find(|t| t["name"] == "kb_orient").unwrap();
    assert_eq!(kb_orient["annotations"]["readOnlyHint"], true);
    assert!(kb_orient["inputSchema"]["properties"]["claim_durable"].is_null());
    assert!(kb_orient["inputSchema"]["properties"]["claim_worker"].is_null());

    assert_eq!(lines[1]["result"]["isError"], true);
    assert!(lines[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("PROTOCOL_NOT_BOUND"));
    assert_eq!(lines[2]["result"]["isError"], false);
    assert_eq!(
        lines[2]["result"]["structuredContent"]["lease"]["worker_id"],
        "w1"
    );
    assert_eq!(lines[3]["result"]["isError"], true);
    assert!(lines[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("LEASE_HELD"));
    assert_eq!(lines[4]["result"]["isError"], false);
    assert_eq!(
        lines[4]["result"]["structuredContent"]["action"],
        "released"
    );
}
