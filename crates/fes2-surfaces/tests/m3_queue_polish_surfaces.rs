#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, cache: &Path, args: &[&str]) -> TestResult<(i32, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache)
        .env_remove("FES2_ACTOR")
        .env_remove("FES2_AUTHOR")
        .env_remove("FES2_FORMAT")
        .args(["-C", cwd.to_str().unwrap()])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn run_fes_json(cwd: &Path, cache: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let mut full = vec!["--format", "json"];
    full.extend_from_slice(args);
    let (code, stdout, stderr) = run_fes(cwd, cache, &full)?;
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[cfg(unix)]
fn http_request(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let raw = match body {
        Some(payload) => format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        ),
    };
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, body_str) = resp.split_once("\r\n\r\n").ok_or("malformed HTTP resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing HTTP status")?;
    Ok((
        status,
        serde_json::from_str(body_str).unwrap_or(Value::Null),
    ))
}

#[cfg(unix)]
fn mcp_stdio_batch(cwd: &Path, cache: &Path, reqs: &[Value]) -> TestResult<Vec<Value>> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cache)
        .args(["-C", cwd.to_str().unwrap(), "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let stdin = child.stdin.as_mut().ok_or("missing stdin")?;
        for r in reqs {
            writeln!(stdin, "{r}")?;
        }
    }
    let out = child.wait_with_output()?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "mcp stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut parsed = Vec::new();
    for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
        parsed.push(serde_json::from_str(line)?);
    }
    Ok(parsed)
}

fn seed_two_kb_workspace(root: &Path, cache: &Path) -> TestResult {
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"m3p\"\n\n[kbs.main]\npath = \"main\"\n\n[kbs.remote]\npath = \"remote\"\n",
    )?;
    for kb in ["main", "remote"] {
        let (c, _, e) = run_fes(
            root,
            cache,
            &["init", kb, "--name", kb, "--template", "software"],
        )?;
        assert_eq!(c, 0, "init {kb}: {e}");
    }
    let create_cmds: &[&[&str]] = &[
        &[
            "create",
            "-k",
            "remote",
            "-t",
            "backlog_item",
            "--id",
            "dep-1",
            "--title",
            "Remote dep",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
        ],
        &[
            "create",
            "-k",
            "main",
            "-t",
            "backlog_item",
            "--id",
            "t-1",
            "--title",
            "Main task",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "blocked_by=remote:dep-1",
        ],
    ];
    for args in create_cmds {
        assert_eq!(run_fes_json(root, cache, args)?.0, 0);
    }
    Ok(())
}

#[test]
fn cli_asks_extra_fields_board_parked_badge_and_cross_kb_oob_sync() -> TestResult {
    let tmp = TempDir::new()?;
    let root = tmp.path();
    let cache = root.join("cache");
    seed_two_kb_workspace(root, &cache)?;

    let ask_md = root.join("main/backlog/t-ask.md");
    std::fs::write(
        &ask_md,
        "---\nid: t-ask\ntitle: Need Vendor Signoff\ntype: backlog_item\nkind: feature\nstatus: accepted\nask:\n  for: reviewer\n  kind: decision\n  question: \"Use option A or B?\"\n  context: \"Option A is cheaper.\"\n---\nBody.\n",
    )?;
    let (ac, asks_json, ae) = run_fes_json(root, &cache, &["queue", "asks", "-k", "main"])?;
    assert_eq!(ac, 0, "asks stderr={ae}");
    assert_eq!(asks_json["total"], 1);
    assert_eq!(asks_json["items"][0]["ask"]["for"], "reviewer");
    assert_eq!(asks_json["items"][0]["ask"]["kind"], "decision");
    assert_eq!(
        asks_json["items"][0]["ask"]["question"],
        "Use option A or B?"
    );
    assert_eq!(
        asks_json["items"][0]["ask"]["context"],
        "Option A is cheaper."
    );

    let (pc, _, pe) = run_fes_json(
        root,
        &cache,
        &[
            "queue",
            "park",
            "main:t-ask",
            "--awaiting",
            "ops\x1b[31m-team",
            "--retest-after",
            "2027-02-01",
        ],
    )?;
    assert_eq!(pc, 0, "park stderr={pe}");
    let (bc, board_text, be) = run_fes(
        root,
        &cache,
        &["queue", "board", "-k", "main", "--format", "text"],
    )?;
    assert_eq!(bc, 0, "board text stderr={be}");
    assert!(board_text.contains("[parked]"), "{board_text}");
    assert!(board_text.contains("retest=2027-02-01"), "{board_text}");
    assert!(
        !board_text.contains('\x1b'),
        "raw ESC leaked: {board_text:?}"
    );

    let (rc0, r0, _) = run_fes_json(root, &cache, &["queue", "ready", "-k", "main"])?;
    assert_eq!(rc0, 0);
    assert_eq!(r0["total_ready"], 0);

    let dep_path = root.join("remote/backlog/dep-1.md");
    let dep_raw = std::fs::read_to_string(&dep_path)?;
    std::fs::write(
        &dep_path,
        dep_raw.replace("status: accepted", "status: done") + "\n<!-- oob -->\n",
    )?;

    let (rc1, r1, _) = run_fes_json(root, &cache, &["queue", "ready", "-k", "main"])?;
    assert_eq!(rc1, 0);
    assert_eq!(r1["total_ready"], 1);
    assert_eq!(r1["items"][0]["entry_ref"], "main:t-1");

    let (cc1, c1, _) = run_fes_json(root, &cache, &["queue", "check-ready", "-k", "main", "t-1"])?;
    assert_eq!(cc1, 0);
    assert_eq!(c1["ready"], true);
    Ok(())
}

fn write_claimable_surface_kb(kb_dir: &Path) -> TestResult {
    std::fs::create_dir_all(kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: proj
types:
  note:
    fields: {}
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: assignee
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        ask: ask
        dispatchable_states: [accepted]
        claimed_state: in_progress
        release_state: accepted
        review_state: review
        approved_state: done
        write_through: true
        default_ttl_secs: 2400
        claimable_states: [accepted, in_progress]
        exclude_id_prefixes: [epic-]
        ask_fields:
          for: assignee
          kind: ask_kind
    state_machine:
      field: status
      initial: proposed
      settled: [done, wont_do]
      states: [proposed, accepted, in_progress, review, done, wont_do]
    fields:
      status: { type: select, options: [proposed, accepted, in_progress, review, done, wont_do], default: proposed, required: true }
      assignee: { type: text }
      parked_awaiting: { type: text }
      retest_after: { type: date }
      ask: { type: object }
      ask_kind: { type: text }
"#,
    )?;
    Ok(())
}

#[cfg(unix)]
fn seed_claimable_surface_entries(kb_dir: &Path, cache: &Path) -> TestResult {
    let items: &[&[&str]] = &[
        &["create", "-t", "note", "--id", "n-1", "--title", "Plain"],
        &[
            "create",
            "-t",
            "task",
            "--id",
            "t-1",
            "--title",
            "Work 1",
            "-f",
            "status=accepted",
        ],
        &[
            "create",
            "-t",
            "task",
            "--id",
            "t-2",
            "--title",
            "Work 2",
            "-f",
            "status=accepted",
        ],
        &[
            "create",
            "-t",
            "task",
            "--id",
            "t-3",
            "--title",
            "Work 3",
            "-f",
            "status=accepted",
        ],
        &[
            "create",
            "-t",
            "task",
            "--id",
            "t-done",
            "--title",
            "Done",
            "-f",
            "status=done",
        ],
        &[
            "create",
            "-t",
            "task",
            "--id",
            "epic-1",
            "--title",
            "Epic",
            "-f",
            "status=accepted",
        ],
    ];
    for args in items {
        assert_eq!(run_fes_json(kb_dir, cache, args)?.0, 0);
    }
    Ok(())
}

#[test]
fn cli_schema_and_orient_expose_protocols_claimable() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("proj");
    let cache = tmp.path().join("cache");
    write_claimable_surface_kb(&kb_dir)?;

    let (sc_txt, schema_text, se_txt) = run_fes(&kb_dir, &cache, &["schema", "--format", "text"])?;
    assert_eq!(sc_txt, 0, "schema text stderr={se_txt}");
    for needle in [
        "protocols.claimable:",
        "dispatchable_states=[accepted]",
        "review_state=review",
        "approved_state=done",
        "parked_awaiting=parked_awaiting",
        "retest_after=retest_after",
        "ask=ask",
        "write_through=true",
        "claimed_state=in_progress",
        "release_state=accepted",
        "default_ttl_secs=2400",
        "claimable_states=[accepted, in_progress]",
        "ask_for=assignee",
        "ask_fields={for: assignee, kind: ask_kind}",
        "exclude_id_prefixes=[epic-]",
    ] {
        assert!(
            schema_text.contains(needle),
            "schema text missing '{needle}':\n{schema_text}"
        );
    }

    let (sc_json, schema_json, _) = run_fes_json(&kb_dir, &cache, &["schema"])?;
    assert_eq!(sc_json, 0);
    let cl = &schema_json["kbs"][0]["types"]["task"]["protocols"]["claimable"];
    assert_eq!(cl["review_state"], "review");
    assert_eq!(cl["approved_state"], "done");
    assert_eq!(cl["dispatchable_states"], json!(["accepted"]));
    assert_eq!(cl["write_through"], true);
    assert_eq!(cl["default_ttl_secs"], 2400);
    assert_eq!(cl["ask"], "ask");
    assert_eq!(cl["parked_awaiting"], "parked_awaiting");
    assert_eq!(cl["retest_after"], "retest_after");
    assert!(schema_json["kbs"][0]["types"]["note"]["protocols"].is_null());

    let (oc_txt, orient_text, oe_txt) = run_fes(&kb_dir, &cache, &["orient", "--format", "text"])?;
    assert_eq!(oc_txt, 0, "orient text stderr={oe_txt}");
    assert!(orient_text.contains("claimable:"), "{orient_text}");
    assert!(orient_text.contains("review_state=review"), "{orient_text}");

    let (oc_json, orient_json, _) = run_fes_json(&kb_dir, &cache, &["orient"])?;
    assert_eq!(oc_json, 0);
    assert_eq!(
        orient_json["kbs"][0]["types"]["task"]["protocols"]["claimable"]["approved_state"],
        "done"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn cli_rpc_mcp_unpark_and_claim_guards() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("proj");
    let cache = tmp.path().join("cache");
    write_claimable_surface_kb(&kb_dir)?;
    seed_claimable_surface_entries(&kb_dir, &cache)?;

    // 1. CLI park -> unpark --dry-run -> unpark
    assert_eq!(
        run_fes_json(
            &kb_dir,
            &cache,
            &[
                "queue",
                "park",
                "t-1",
                "--awaiting",
                "ops",
                "--retest-after",
                "2027-03-01",
            ],
        )?
        .0,
        0
    );
    let (dc, dry_val, _) = run_fes_json(&kb_dir, &cache, &["queue", "unpark", "t-1", "--dry-run"])?;
    assert_eq!(dc, 0);
    assert_eq!(dry_val["dry_run"], true);
    assert_eq!(dry_val["changed"], true);

    let (uc, unpark_val, ue) = run_fes_json(&kb_dir, &cache, &["queue", "unpark", "t-1"])?;
    assert_eq!(uc, 0, "unpark stderr={ue}");
    assert_eq!(unpark_val["changed"], true);
    let (_, cr_val, _) = run_fes_json(&kb_dir, &cache, &["queue", "check-ready", "t-1"])?;
    assert_eq!(cr_val["ready"], true);

    // 2. HTTP RPC `queue_unpark` + `/api/v2` discovery
    assert_eq!(
        run_fes_json(
            &kb_dir,
            &cache,
            &["queue", "park", "t-2", "--awaiting", "legal"],
        )?
        .0,
        0
    );
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("daemon.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let tok = daemon.token().to_owned();
    let (dst, disc) = http_request(&daemon, &tok, "GET", "/api/v2", None)?;
    assert_eq!(dst, 200);
    assert!(disc["rpc_ops"]["queue_unpark"].is_object(), "{disc}");
    let (ust, uresp) = http_request(
        &daemon,
        &tok,
        "POST",
        "/api/v2/rpc",
        Some(r#"{"op":"queue_unpark","params":{"id":"t-2"}}"#),
    )?;
    assert_eq!(ust, 200, "{uresp}");
    assert_eq!(uresp["ok"], true);
    assert_eq!(uresp["result"]["changed"], true);

    assert_mcp_unpark_and_claim_guards(&kb_dir, &cache)
}

#[cfg(unix)]
fn assert_mcp_unpark_and_claim_guards(kb_dir: &Path, cache: &Path) -> TestResult {
    // 3. MCP `queue_act` action=`unpark` AND strict 15-tool invariant
    assert_eq!(
        run_fes_json(
            kb_dir,
            cache,
            &[
                "queue",
                "park",
                "t-3",
                "--awaiting",
                "qa",
                "--retest-after",
                "2027-04-01",
            ],
        )?
        .0,
        0
    );
    let mcp_resps = mcp_stdio_batch(
        kb_dir,
        cache,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "queue_act", "arguments": {"action": "unpark", "id": "t-3", "dry_run": true}}}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "queue_act", "arguments": {"action": "unpark", "id": "t-3"}}}),
        ],
    )?;
    let tools = mcp_resps[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "must preserve 15-tool MCP invariant");
    assert_eq!(mcp_resps[1]["result"]["isError"], false);
    assert_eq!(mcp_resps[1]["result"]["structuredContent"]["dry_run"], true);
    assert_eq!(mcp_resps[2]["result"]["isError"], false);
    assert_eq!(mcp_resps[2]["result"]["structuredContent"]["changed"], true);

    // 4. `fes queue claim` rejects settled, excluded, and non-claimable entries
    for (target, expected_code) in [
        ("t-done", "TRANSITION_DENIED"),
        ("epic-1", "VALIDATION_FAILED"),
        ("n-1", "PROTOCOL_NOT_BOUND"),
    ] {
        let (code, val, _) =
            run_fes_json(kb_dir, cache, &["queue", "claim", target, "--worker", "w1"])?;
        assert_eq!(code, 1, "expected exit 1 for {target}: {val}");
        assert_eq!(
            val["error"]["code"], expected_code,
            "target={target}: {val}"
        );
    }
    Ok(())
}
