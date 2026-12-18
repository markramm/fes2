#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::Write;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

fn run_fes(
    cwd: &Path,
    extra_env: &[(&str, &str)],
    args: &[&str],
    stdin_data: Option<&str>,
) -> Result<(i32, Value, String), String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .args(["-C"])
        .arg(cwd)
        .args(args)
        .env("FES2_FORMAT", "json")
        .envs(extra_env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    if let Some(payload) = stdin_data {
        let mut sin = child.stdin.take().ok_or("missing stdin")?;
        sin.write_all(payload.as_bytes())
            .map_err(|e| format!("stdin write failed: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait failed: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let parsed = if !stdout.trim().is_empty() {
        serde_json::from_str(&stdout).unwrap_or(Value::Null)
    } else if !stderr.trim().is_empty() {
        serde_json::from_str(&stderr).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok((code, parsed, stderr))
}

#[cfg(unix)]
fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> Result<(u16, String, String), String> {
    let mut stream = daemon
        .open_http_pair_stream()
        .map_err(|e| format!("http pair connect: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(req_raw.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP response status line: {hdrs}"))?;
    Ok((status, hdrs.to_owned(), body.to_owned()))
}

#[cfg(unix)]
fn read_sse_event_until(
    reader: &mut BufReader<UnixStream>,
    target_event: &str,
) -> Result<String, String> {
    let mut event_name = String::new();
    for _ in 0..40 {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("sse read: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(ev) = trimmed.strip_prefix("event: ") {
            event_name = ev.to_owned();
        } else if let Some(data) = trimmed.strip_prefix("data: ") {
            if event_name == target_event {
                return Ok(data.to_owned());
            }
        }
    }
    Err(format!("timed out waiting for SSE event '{target_event}'"))
}

fn init_research_claim_kb(kb_dir: &Path, id: &str) -> Result<(), String> {
    let kb_str = kb_dir.to_str().ok_or("non-utf8 path")?;
    let parent = kb_dir.parent().ok_or("missing parent")?;
    if run_fes(
        parent,
        &[],
        &["init", kb_str, "--template", "research"],
        None,
    )?
    .0 != 0
    {
        return Err("fes init failed".into());
    }
    let kb_yaml_path = kb_dir.join("kb.yaml");
    let raw = std::fs::read_to_string(&kb_yaml_path).map_err(|e| e.to_string())?;
    std::fs::write(
        &kb_yaml_path,
        format!("{raw}\nepistemic:\n  require_primary_tier: true\n"),
    )
    .map_err(|e| e.to_string())?;
    let create_args = [
        "create",
        "-t",
        "claim",
        "--id",
        id,
        "--title",
        "Policy rate",
        "-b",
        "Rate is 4.25%. ^b1",
    ];
    if run_fes(kb_dir, &[], &create_args, None)?.0 != 0 {
        return Err("fes create failed".into());
    }
    Ok(())
}

#[test]
fn adr0008_source_tier_anti_laundering_and_verdict_resolution() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("res-kb");
    init_research_claim_kb(&kb_dir, "c-rate").unwrap();

    // 1. kb:* self-citation, missing tier, and Tier 3 are all refused
    let (c1, e1, _) = run_fes(
        &kb_dir,
        &[],
        &[
            "meta",
            "verify",
            "c-rate",
            "--target",
            "^b1",
            "--source",
            "kb:other",
            "--source-tier",
            "1A",
            "--note",
            "self",
        ],
        None,
    )
    .unwrap();
    assert_eq!(c1, 1);
    assert_eq!(e1["error"]["code"], "VALIDATION_FAILED");

    let (c2, e2, _) = run_fes(
        &kb_dir,
        &[],
        &[
            "meta",
            "verify",
            "c-rate",
            "--target",
            "^b1",
            "--source",
            "filing.pdf",
            "--note",
            "no tier",
        ],
        None,
    )
    .unwrap();
    assert_eq!(c2, 1);
    assert_eq!(e2["error"]["code"], "VALIDATION_FAILED");

    let (c3, _, _) = run_fes(
        &kb_dir,
        &[],
        &[
            "meta",
            "verify",
            "c-rate",
            "--target",
            "^b1",
            "--source",
            "blog.html",
            "--source-tier",
            "3",
            "--note",
            "blog",
        ],
        None,
    )
    .unwrap();
    assert_eq!(c3, 1);

    // 2. Tier 1A with double-ended metadata promotes to verified
    let args4 = [
        "meta",
        "verify",
        "c-rate",
        "--target",
        "^b1",
        "--source",
        "filing.pdf",
        "--source-tier",
        "1A",
        "--source-hash",
        "blake3:src111",
        "--layer-hash",
        "blake3:lay222",
        "--locator",
        "p.12",
        "--excerpt",
        "Rate is 4.25%",
        "--as-of",
        "2026-12-01",
        "--note",
        "Primary filing checked",
    ];
    let (c4, v4, _) = run_fes(&kb_dir, &[], &args4, None).unwrap();
    assert_eq!(c4, 0);
    assert_eq!(v4["epistemic"]["state"], "verified");
    assert_eq!(v4["records"][0]["record"]["data"]["source_tier"], "1A");
    assert_eq!(
        v4["records"][0]["record"]["data"]["source_hash"],
        "blake3:src111"
    );
    assert_eq!(
        v4["records"][0]["record"]["data"]["layer_hash"],
        "blake3:lay222"
    );
}

#[test]
fn editorial_wrong_verdict_contests_until_resolved() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("verdict-kb");
    init_research_claim_kb(&kb_dir, "c-rate").unwrap();
    let base = [
        "meta",
        "verify",
        "c-rate",
        "--target",
        "^b1",
        "--source",
        "filing.pdf",
        "--source-tier",
        "1A",
        "--note",
        "ok",
    ];
    assert_eq!(run_fes(&kb_dir, &[], &base, None).unwrap().0, 0);

    let wrong = [
        "meta",
        "verify",
        "c-rate",
        "--verdict",
        "wrong",
        "--source",
        "errata.pdf",
        "--note",
        "Errata",
    ];
    let (c5, v5, _) = run_fes(&kb_dir, &[], &wrong, None).unwrap();
    assert_eq!(c5, 0);
    assert_eq!(v5["epistemic"]["state"], "contested");
    let wrong_id = v5["records"][1]["record"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = [
        "meta",
        "resolve",
        "c-rate",
        "--challenge",
        &wrong_id,
        "--note",
        "Superseded",
    ];
    let (c6, v6, _) = run_fes(&kb_dir, &[], &res, None).unwrap();
    assert_eq!(c6, 0);
    assert_eq!(v6["epistemic"]["state"], "verified");
}

#[test]
fn proviso_sweep_enforces_clean_verified_absence() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("proviso-kb");
    init_research_claim_kb(&kb_dir, "c-rate").unwrap();

    let (cb, _, _) = run_fes(
        &kb_dir,
        &[],
        &["meta", "sweep", "c-rate", "--from-proviso", "-"],
        Some(r#"{"outcome":"RateLimited","scope":"pacer"}"#),
    )
    .unwrap();
    assert_eq!(cb, 1);
    let (cd, _, _) = run_fes(
        &kb_dir,
        &[],
        &["meta", "sweep", "c-rate", "--from-proviso", "-"],
        Some(r#"{"outcome":"VerifiedAbsence","coverage":{"is_clean":false}}"#),
    )
    .unwrap();
    assert_eq!(cd, 1);
    let clean = r#"{"outcome":"VerifiedAbsence","scope":"pacer-2026","coverage":{"is_clean":true,"asked":["docket-9"],"not_searched":["sealed"],"caveats":["post-2025"]}}"#;
    let (cok, vok, _) = run_fes(
        &kb_dir,
        &[],
        &["meta", "sweep", "c-rate", "--from-proviso", "-"],
        Some(clean),
    )
    .unwrap();
    assert_eq!(cok, 0);
    let last_rec = vok["records"].as_array().unwrap().last().unwrap();
    assert_eq!(last_rec["record"]["verdict"], "supports_absence");
    assert_eq!(last_rec["record"]["data"]["asked"][0], "docket-9");
}

#[test]
fn mcp_stdio_lists_15_tools_and_enforces_write_validation() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("mcp-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &[],
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", tmp.path().join("cache"))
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
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_create","arguments":{"title":"MCP Note","id":"mcp-1","body":"Hello MCP."}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kb_patch","arguments":{"id":"mcp-1","bogus_key":true,"ops":[{"op":"set","field":"summary","value":"s"}]}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"kb_query","arguments":{"text":"Hello"}}}),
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
    assert_eq!(lines[0]["result"]["protocolVersion"], "2024-11-05");
    let tools = lines[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let ro_count = tools
        .iter()
        .filter(|t| t["annotations"]["readOnlyHint"] == true)
        .count();
    let del = tools.iter().find(|t| t["name"] == "kb_delete").unwrap();
    assert_eq!(
        ro_count, 8,
        "kb_orient is readOnlyHint=true since it no longer claims over MCP"
    );
    assert_eq!(del["annotations"]["destructiveHint"], true);

    assert_eq!(lines[2]["result"]["isError"], false);
    assert_eq!(lines[3]["result"]["isError"], true);
    let err_text = lines[3]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(err_text.contains("did_you_mean"));
    assert_eq!(lines[4]["result"]["structuredContent"]["total"], 1);
}

#[cfg(unix)]
#[test]
fn serve_daemon_enforces_loopback_guards_and_token_auth() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sec-srv");
    assert_eq!(
        run_fes(
            tmp.path(),
            &[],
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    let tok_file = tmp.path().join("state/serve.token");
    assert!(start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "0.0.0.0:0".to_owned(),
        socket: None,
        token_file: Some(tok_file.clone()),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .is_err());

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tok_file.clone()),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&tok_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let addr = daemon.http_addr();
    assert!(addr.port() > 0);
    let tok = daemon.token();
    assert_eq!(
        http_exchange(
            &daemon,
            "GET /api/v2/health HTTP/1.1\r\nHost: evil.com\r\nConnection: close\r\n\r\n"
        )
        .unwrap()
        .0,
        403
    );
    let bad_orig = format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: https://evil.com\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n");
    assert_eq!(http_exchange(&daemon, &bad_orig).unwrap().0, 403);
    let bypass_orig = format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:80@evil.com\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n");
    assert_eq!(http_exchange(&daemon, &bypass_orig).unwrap().0, 403);
    assert_eq!(
        http_exchange(
            &daemon,
            &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
        )
        .unwrap()
        .0,
        401
    );

    let (s_cook, hdrs, _) = http_exchange(&daemon, &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).unwrap();
    assert_eq!(s_cook, 200);
    assert!(hdrs.contains("HttpOnly") && hdrs.contains("SameSite=Strict") && !hdrs.contains(tok));
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn serve_daemon_streams_sse_mcp_and_routes_cli_with_wal_fallback() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("srv-kb");
    assert_eq!(
        run_fes(
            tmp.path(),
            &[],
            &["init", kb_dir.to_str().unwrap(), "--template", "notes"],
            None
        )
        .unwrap()
        .0,
        0
    );

    let sock_file = tmp.path().join("fes2.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: Some(sock_file.clone()),
        token_file: Some(tmp.path().join("state/serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let (s_sess, sess_hdrs, _) = http_exchange(&daemon, &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).unwrap();
    assert_eq!(s_sess, 200);
    let session_cookie = sess_hdrs
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .unwrap()
        .to_owned();
    assert!(!session_cookie.contains(&tok));
    let mut sse_stream = daemon.open_http_pair_stream().unwrap();
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    sse_stream.write_all(format!("GET /api/v2/events HTTP/1.1\r\nHost: {addr}\r\nCookie: {session_cookie}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut hdr_buf = String::new();
    while !hdr_buf.ends_with(": connected\n\n") {
        let mut l = String::new();
        sse_reader.read_line(&mut l).unwrap();
        hdr_buf.push_str(&l);
    }

    let rpc_body = json!({"op":"create","params":{"kb":null,"entry_type":"note","id":"d-1","title":"Daemon Note","summary":null,"tags":[],"fields":{},"body":"From RPC.","dry_run":false}}).to_string();
    let (s_rpc, _, b_rpc) = http_exchange(&daemon, &format!("POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", rpc_body.len(), rpc_body)).unwrap();
    assert_eq!(s_rpc, 200);
    assert_eq!(serde_json::from_str::<Value>(&b_rpc).unwrap()["ok"], true);
    assert!(read_sse_event_until(&mut sse_reader, "entry.created")
        .unwrap()
        .contains("d-1"));

    let mcp_body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kb_patch","arguments":{"id":"d-1","ops":[{"op":"set","field":"summary","value":"Patched via HTTP MCP"}]}}}).to_string();
    let (s_mcp, _, b_mcp) = http_exchange(&daemon, &format!("POST /mcp HTTP/1.1\r\nHost: {addr}\r\nX-Fes2-Token: {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", mcp_body.len(), mcp_body)).unwrap();
    assert_eq!(s_mcp, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&b_mcp).unwrap()["result"]["isError"],
        false
    );
    assert!(read_sse_event_until(&mut sse_reader, "entry.patched")
        .unwrap()
        .contains("d-1"));
    drop(sse_reader);

    let sock_str = sock_file.to_str().unwrap();
    let sock_env = [("FES2_DAEMON_SOCKET", sock_str)];
    let no_daemon_env = [("FES2_DAEMON_SOCKET", sock_str), ("FES2_NO_DAEMON", "1")];
    let (q1, vq1, e1) = run_fes(&kb_dir, &sock_env, &["get", "d-1"], None).unwrap();
    assert_eq!(q1, 0, "vq1={vq1} e1={e1}");
    assert_eq!(vq1["fields"]["summary"], "Patched via HTTP MCP");

    daemon.shutdown();
    let (q_dead, v_dead, _) = run_fes(&kb_dir, &sock_env, &["get", "d-1"], None).unwrap();
    assert_eq!(q_dead, 3, "expected IO_ERROR exit 3: {v_dead}");
    assert_eq!(v_dead["error"]["code"], "IO_ERROR");
    let (q2, vq2, _) = run_fes(&kb_dir, &no_daemon_env, &["get", "d-1"], None).unwrap();
    assert_eq!(q2, 0);
    assert_eq!(vq2["fields"]["summary"], "Patched via HTTP MCP");
}

#[test]
fn mcp_setup_and_skill_install_generate_expected_files() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("setup-kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let seed = r#"{"mcpServers":{"other":{"command":"echo"}}}"#;
    std::fs::write(kb_dir.join(".mcp.json"), seed).unwrap();

    let (c1, _, _) = run_fes(&kb_dir, &[], &["mcp-setup", "--project"], None).unwrap();
    assert_eq!(c1, 0);
    let raw = std::fs::read_to_string(kb_dir.join(".mcp.json")).unwrap();
    let mcp_json: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(mcp_json["mcpServers"]["other"]["command"], "echo");
    assert_eq!(mcp_json["mcpServers"]["fes2"]["command"], "fes2");

    let skill_args = ["skill", "install", "--target", "claude"];
    let (c2, _, _) = run_fes(&kb_dir, &[], &skill_args, None).unwrap();
    assert_eq!(c2, 0);
    let skill_md = std::fs::read_to_string(kb_dir.join(".claude/skills/fes2/SKILL.md")).unwrap();
    assert!(skill_md.contains("--source-tier") && skill_md.contains("fes commit"));
}
