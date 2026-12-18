#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeSet;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Barrier};
use std::time::Duration;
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

fn setup_software_kb() -> (TempDir, PathBuf, PathBuf) {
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

fn seed_item(kb_dir: &Path, cache_dir: &Path, id: &str, status: &str, prio: &str, extra: &[&str]) {
    let status_kv = format!("status={status}");
    let prio_kv = format!("priority={prio}");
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
        &status_kv,
        "-f",
        &prio_kv,
    ];
    for e in extra {
        args.push("-f");
        args.push(e);
    }
    let (c, _, err) = run_fes(kb_dir, cache_dir, &args);
    assert_eq!(c, 0, "create {id} failed: {err}");
}

#[cfg(unix)]
fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> (u16, String) {
    let mut stream = daemon.open_http_pair_stream().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(req_raw.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap();
    (status, body.to_owned())
}

#[test]
fn cli_queue_pull_submit_and_review_workflow() {
    let (_tmp, kb_dir, cache_dir) = setup_software_kb();

    let (c_empty, v_empty, err_empty) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "pull-next", "--worker", "w-1"],
    );
    assert_eq!(c_empty, 0, "empty pull-next failed: {err_empty}");
    assert_eq!(v_empty["claimed"], false);

    seed_item(&kb_dir, &cache_dir, "t-prop", "proposed", "critical", &[]);
    seed_item(&kb_dir, &cache_dir, "t-work", "accepted", "high", &[]);

    let (c_chk, v_chk, _) = run_fes(&kb_dir, &cache_dir, &["queue", "check-ready", "t-prop"]);
    assert_eq!(c_chk, 0);
    assert_eq!(v_chk["ready"], false);
    assert_eq!(v_chk["status"], "proposed");

    let (c_old, v_old, _) = run_fes(&kb_dir, &cache_dir, &["queue", "oldest"]);
    assert_eq!(c_old, 0);
    assert_eq!(v_old["items"][0]["id"], "t-work");

    let (c_pull, v_pull, e_pull) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "pull-next", "--worker", "w-1", "--ttl", "600"],
    );
    assert_eq!(c_pull, 0, "pull-next failed: {e_pull}");
    assert_eq!(v_pull["claimed"], true);
    assert_eq!(v_pull["item"]["id"], "t-work");
    assert_eq!(v_pull["lease"]["worker_id"], "w-1");

    let (c_sub, v_sub, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "submit",
            "t-work",
            "--worker",
            "w-1",
            "--note",
            "Ready for review",
        ],
    );
    assert_eq!(c_sub, 0);
    assert_eq!(v_sub["action"], "transition:review");

    let (c_rq, v_rq, _) = run_fes(&kb_dir, &cache_dir, &["queue", "review-queue"]);
    assert_eq!(c_rq, 0);
    assert_eq!(v_rq["total"], 1);
    assert_eq!(v_rq["items"][0]["id"], "t-work");

    let (c_claim, v_claim, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "t-work", "--worker", "rev-lease"],
    );
    assert_eq!(c_claim, 1);
    assert_eq!(v_claim["error"]["code"], "TRANSITION_DENIED");

    let (c_no_reason, v_no_reason, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "review",
            "t-work",
            "--request-changes",
            "--reviewer",
            "rev-1",
        ],
    );
    assert_eq!(c_no_reason, 1);
    assert_eq!(v_no_reason["error"]["code"], "TRANSITION_DENIED");
    let (_, v_still, _) = run_fes(&kb_dir, &cache_dir, &["queue", "check-ready", "t-work"]);
    assert_eq!(v_still["status"], "review");
    assert!(v_still["active_lease"].is_null());

    let (c_chg, v_chg, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "queue",
            "review",
            "t-work",
            "--request-changes",
            "--reviewer",
            "rev-1",
            "--reason",
            "Needs doc update",
        ],
    );
    assert_eq!(c_chg, 0);
    assert_eq!(v_chg["verdict"], "changes_requested");
    assert_eq!(v_chg["to_status"], "accepted");
    assert!(v_chg["lease"].is_null());

    let (c_ready, v_ready, _) = run_fes(&kb_dir, &cache_dir, &["queue", "ready"]);
    assert_eq!(c_ready, 0);
    assert_eq!(v_ready["items"][0]["id"], "t-work");

    let (c_meta, v_meta, _) = run_fes(&kb_dir, &cache_dir, &["meta", "list", "t-work"]);
    assert_eq!(c_meta, 0);
    let kinds: Vec<&str> = v_meta["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["record"]["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"review") && kinds.contains(&"work_log"));
}

#[test]
fn cli_queue_pull_next_concurrent_race_and_lease_held_exit_4() {
    let (_tmp, kb_dir, cache_dir) = setup_software_kb();
    seed_item(&kb_dir, &cache_dir, "r-1", "accepted", "critical", &[]);
    seed_item(&kb_dir, &cache_dir, "r-2", "accepted", "high", &[]);

    let workers = 6usize;
    let barrier = Arc::new(Barrier::new(workers));
    let outcomes: Vec<_> = std::thread::scope(|s| {
        (0..workers)
            .map(|i| {
                let b = Arc::clone(&barrier);
                let (kb, cache) = (&kb_dir, &cache_dir);
                s.spawn(move || {
                    let w = format!("cli-w-{i}");
                    b.wait();
                    run_fes(kb, cache, &["queue", "pull-next", "--worker", &w])
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect()
    });

    let mut winners = BTreeSet::new();
    for (code, val, err) in &outcomes {
        if *code == 0 {
            if val["claimed"] == true {
                let id = val["item"]["id"].as_str().unwrap().to_owned();
                assert!(winners.insert(id), "duplicate winner: {outcomes:?}");
            }
        } else {
            assert_eq!(
                *code, 4,
                "expected exit 4 for race loser, got {code}: {err}"
            );
            assert_eq!(val["error"]["code"], "LEASE_HELD");
        }
    }
    assert_eq!(
        winners.len(),
        2,
        "expected both items claimed once: {outcomes:?}"
    );

    let (c_claim, v_claim, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "claim", "r-1", "--worker", "loser-w"],
    );
    assert_eq!(c_claim, 4);
    assert_eq!(v_claim["error"]["code"], "LEASE_HELD");

    let (c_sub, v_sub, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["queue", "submit", "r-1", "--worker", "loser-w"],
    );
    assert_eq!(c_sub, 4);
    assert_eq!(v_sub["error"]["code"], "LEASE_HELD");
}

#[test]
fn cli_queue_park_retest_due_asks_and_absorb() {
    let (_tmp, kb_dir, cache_dir) = setup_software_kb();
    seed_item(&kb_dir, &cache_dir, "t-work", "accepted", "high", &[]);
    seed_item(&kb_dir, &cache_dir, "t-due", "accepted", "medium", &[]);
    seed_item(&kb_dir, &cache_dir, "t-fut", "accepted", "low", &[]);
    seed_item(&kb_dir, &cache_dir, "t-ask", "accepted", "medium", &[]);
    let (c_set, _, err_set) = run_fes(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "t-ask",
            "--set",
            r#"ask={"for":"sec-team","kind":"security_review"}"#,
        ],
    );
    assert_eq!(c_set, 0, "patch ask failed: {err_set}");

    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &["queue", "park", "t-work", "--awaiting", "ops-team"]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &cache_dir,
            &[
                "queue",
                "park",
                "t-due",
                "--awaiting",
                "ops-team",
                "--retest-after",
                "2020-01-01"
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
                "queue",
                "park",
                "t-fut",
                "--awaiting",
                "ops-team",
                "--retest-after",
                "2099-01-01"
            ]
        )
        .0,
        0
    );

    let (c_ready, v_ready, _) = run_fes(&kb_dir, &cache_dir, &["queue", "ready"]);
    assert_eq!(c_ready, 0);
    let ready_ids: Vec<&str> = v_ready["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(ready_ids, vec!["t-ask"]);

    let (c_chk, v_chk, _) = run_fes(&kb_dir, &cache_dir, &["queue", "check-ready", "t-work"]);
    assert_eq!(c_chk, 0);
    assert_eq!(v_chk["ready"], false);
    assert_eq!(v_chk["parked_awaiting"], "ops-team");

    let (c_due, v_due, _) = run_fes(&kb_dir, &cache_dir, &["queue", "retest-due"]);
    assert_eq!(c_due, 0);
    assert_eq!(v_due["total"], 1);
    assert_eq!(v_due["items"][0]["id"], "t-due");

    let (c_ret, v_ret, _) = run_fes(&kb_dir, &cache_dir, &["queue", "retest-due", "--undated"]);
    assert_eq!(c_ret, 0);
    assert_eq!(v_ret["total"], 1);
    assert_eq!(v_ret["items"][0]["id"], "t-work");

    verify_cli_asks_and_absorb(&kb_dir, &cache_dir);
}

fn verify_cli_asks_and_absorb(kb_dir: &Path, cache_dir: &Path) {
    let (c_asks_fb, v_asks_fb, _) = run_fes(
        kb_dir,
        cache_dir,
        &["queue", "asks", "--kind", "parked_awaiting"],
    );
    assert_eq!(c_asks_fb, 0);
    assert_eq!(v_asks_fb["total"], 3);
    assert!(v_asks_fb["items"]
        .as_array()
        .unwrap()
        .iter()
        .all(|i| i["from_fallback"] == true));

    let (c_asks, v_asks, _) = run_fes(
        kb_dir,
        cache_dir,
        &[
            "queue",
            "asks",
            "--for",
            "sec-team",
            "--kind",
            "security_review",
        ],
    );
    assert_eq!(c_asks, 0);
    assert_eq!(v_asks["total"], 1);
    assert_eq!(v_asks["items"][0]["id"], "t-ask");
    assert_eq!(v_asks["items"][0]["from_fallback"], false);

    let md_path = kb_dir.join("backlog").join("t-work.md");
    let before_bytes = std::fs::read(&md_path).unwrap();
    let before_mtime = std::fs::metadata(&md_path).unwrap().modified().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let (c_abs, v_abs, _) = run_fes(
        kb_dir,
        cache_dir,
        &[
            "queue",
            "absorb",
            "t-work",
            "--worker",
            "w-2",
            "--note",
            "Tracked in upstream milestone",
        ],
    );
    assert_eq!(c_abs, 0);
    assert!(v_abs["records"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["record"]["kind"] == "absorption"));
    assert_eq!(before_bytes, std::fs::read(&md_path).unwrap());
    assert_eq!(
        before_mtime,
        std::fs::metadata(&md_path).unwrap().modified().unwrap()
    );
    let (c_ml, v_ml, _) = run_fes(
        kb_dir,
        cache_dir,
        &["meta", "list", "t-work", "--kind", "absorption"],
    );
    assert_eq!(c_ml, 0);
    assert_eq!(v_ml["records"].as_array().unwrap().len(), 1);
}

#[test]
fn rpc_and_mcp_15_tool_contract_cover_new_queue_verbs() {
    #[cfg_attr(not(unix), allow(unused_variables))]
    let (tmp, kb_dir, cache_dir) = setup_software_kb();
    seed_item(
        &kb_dir,
        &cache_dir,
        "rpc-1",
        "accepted",
        "medium",
        &["parked_awaiting=vendor"],
    );
    seed_item(&kb_dir, &cache_dir, "mcp-q", "accepted", "high", &[]);

    // The daemon's HTTP test stream is Unix-only.
    #[cfg(unix)]
    verify_http_rpc(&tmp, &kb_dir);
    verify_mcp_queue_contract(&kb_dir, &cache_dir);
}

#[cfg(unix)]
fn verify_http_rpc(tmp: &TempDir, kb_dir: &Path) {
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let (st_disc, body_disc) = http_exchange(
        &daemon,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    );
    assert_eq!(st_disc, 200);
    let disc: Value = serde_json::from_str(&body_disc).unwrap();
    assert!(disc["rpc_ops"]["queue_pull_next"].is_object());
    assert!(disc["rpc_ops"]["queue_check_ready"].is_object());
    assert!(disc["rpc_ops"]["queue_asks"].is_object());

    let rpc_req = json!({"op": "queue_check_ready", "params": {"id": "rpc-1"}}).to_string();
    let (st_rpc, body_rpc) = http_exchange(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rpc_req.len(),
            rpc_req
        ),
    );
    assert_eq!(st_rpc, 200);
    let rpc_val: Value = serde_json::from_str(&body_rpc).unwrap();
    assert_eq!(rpc_val["ok"], true);
    assert_eq!(rpc_val["kind"], "queue_check_ready");
    assert_eq!(rpc_val["result"]["ready"], false);
    assert_eq!(rpc_val["result"]["parked_awaiting"], "vendor");
    daemon.shutdown();
}

fn verify_mcp_queue_contract(kb_dir: &Path, cache_dir: &Path) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cache_dir)
        .arg("-C")
        .arg(kb_dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"check_ready","id":"mcp-q"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"oldest"}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"retest_due","undated":true}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"asks","for":"vendor"}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"pull_next","worker_id":"mcp-w"}}}),
            json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"submit","id":"mcp-q","worker_id":"mcp-w","note":"Done"}}}),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"queue_inspect","arguments":{"action":"review_queue"}}}),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"review","id":"mcp-q","verdict":"changes_requested","reviewer":"mcp-rev"}}}),
            json!({"jsonrpc":"2.0","id":10,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"review","id":"mcp-q","verdict":"changes_requested","reviewer":"mcp-rev","reason":"Re-check"}}}),
            json!({"jsonrpc":"2.0","id":11,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"submit","id":"mcp-q","worker_id":"mcp-w"}}}),
            json!({"jsonrpc":"2.0","id":12,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"review","id":"mcp-q","verdict":"approved","reviewer":"mcp-rev"}}}),
            json!({"jsonrpc":"2.0","id":13,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"park","id":"rpc-1","awaiting":"vendor-2","retest_after":"2026-12-31"}}}),
            json!({"jsonrpc":"2.0","id":14,"method":"tools/call","params":{"name":"queue_act","arguments":{"action":"absorb","id":"rpc-1","note":"Absorbed via MCP"}}}),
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
    assert_eq!(lines.len(), 14);
    let tools = lines[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    assert_eq!(
        tools
            .iter()
            .filter(|t| t["annotations"]["readOnlyHint"] == true)
            .count(),
        8, // kb_orient is read-only over MCP (claims moved to queue_act)
    );
    assert_eq!(lines[1]["result"]["structuredContent"]["ready"], true);
    assert_eq!(
        lines[2]["result"]["structuredContent"]["items"][0]["id"],
        "mcp-q"
    );
    assert_eq!(
        lines[3]["result"]["structuredContent"]["items"][0]["id"],
        "rpc-1"
    );
    assert_eq!(
        lines[4]["result"]["structuredContent"]["items"][0]["id"],
        "rpc-1"
    );
    assert_eq!(lines[5]["result"]["structuredContent"]["claimed"], true);
    assert_eq!(
        lines[5]["result"]["structuredContent"]["item"]["id"],
        "mcp-q"
    );
    assert_eq!(
        lines[6]["result"]["structuredContent"]["action"],
        "transition:review"
    );
    assert_eq!(
        lines[7]["result"]["structuredContent"]["items"][0]["id"],
        "mcp-q"
    );
    assert_eq!(lines[8]["result"]["isError"], true);
    assert_eq!(
        lines[9]["result"]["structuredContent"]["to_status"],
        "accepted"
    );
    assert_eq!(
        lines[10]["result"]["structuredContent"]["action"],
        "transition:review"
    );
    assert_eq!(
        lines[11]["result"]["structuredContent"]["to_status"],
        "done"
    );
    assert_eq!(lines[12]["result"]["structuredContent"]["changed"], true);
    assert_eq!(lines[13]["result"]["isError"], false);
}
