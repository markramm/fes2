#![allow(clippy::expect_used, clippy::unwrap_used)]

use fes2_surfaces::daemon_registry::{register_daemon, unregister_daemon, DaemonRegistryEntry};
use serde_json::Value;
use tempfile::TempDir;

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
fn run_fes(
    cwd: &Path,
    cache_dir: &Path,
    extra_env: &[(&str, &str)],
    args: &[&str],
) -> (i32, Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_FORMAT", "json")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_NO_DAEMON")
        .env_remove("FES2_STATE_DIR")
        .env_remove("FES2_LIBRARY")
        .args(["-C"])
        .arg(cwd)
        .args(args)
        .envs(extra_env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn fes");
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
    (code, parsed, stderr)
}

#[cfg(unix)]
fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> (u16, String, String) {
    let mut stream = daemon.open_http_pair_stream().expect("http pair");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    stream.write_all(req_raw.as_bytes()).expect("write");
    stream.flush().expect("flush");
    let mut buf = String::new();
    stream.read_to_string(&mut buf).expect("read");
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .expect("status");
    (status, hdrs.to_owned(), body.to_owned())
}

#[cfg(unix)]
fn read_sse_event(
    reader: &mut BufReader<UnixStream>,
    target_event: &str,
    predicate: impl Fn(&Value) -> bool,
) -> Value {
    let mut event_name = String::new();
    let mut found = None;
    for _ in 0..80 {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("sse read");
        assert!(n > 0, "SSE stream closed before '{target_event}'");
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(ev) = trimmed.strip_prefix("event: ") {
            event_name = ev.to_owned();
        } else if let Some(data) = trimmed.strip_prefix("data: ") {
            if event_name == target_event {
                let val: Value = serde_json::from_str(data).expect("valid sse json");
                if predicate(&val) {
                    found = Some(val);
                    break;
                }
            }
        }
    }
    found.expect("timed out waiting for expected SSE event")
}

#[cfg(unix)]
fn open_authenticated_sse(daemon: &DaemonHandle) -> BufReader<UnixStream> {
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();
    let (s_sess, sess_hdrs, _) = http_exchange(
        daemon,
        &format!(
            "POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    );
    assert_eq!(s_sess, 200);
    let session_cookie = sess_hdrs
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .expect("session cookie")
        .to_owned();

    let mut sse_stream = daemon.open_http_pair_stream().expect("sse pair");
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(4)))
        .expect("sse timeout");
    sse_stream
        .write_all(
            format!(
                "GET /api/v2/events HTTP/1.1\r\nHost: {addr}\r\nCookie: {session_cookie}\r\n\r\n"
            )
            .as_bytes(),
        )
        .expect("sse req");
    sse_stream.flush().expect("sse flush");
    let mut sse_reader = BufReader::new(sse_stream);
    loop {
        let mut hdr = String::new();
        sse_reader.read_line(&mut hdr).expect("sse hdr");
        if hdr == "\r\n" || hdr == "\n" || hdr.is_empty() {
            break;
        }
    }
    sse_reader
}

#[test]
fn daemons_json_concurrent_registration_and_dead_pid_pruning() {
    let tmp = TempDir::new().unwrap();
    let reg_path = tmp.path().join("state/daemons.json");

    // Seed a bogus dead PID entry to verify pruning on next registration. Only Unix can probe PID
    // liveness; elsewhere every recorded PID counts as alive, and `fes serve` is unsupported there.
    #[cfg(unix)]
    register_daemon(
        &reg_path,
        DaemonRegistryEntry {
            library: "stale".to_owned(),
            cwd: "/tmp/stale".to_owned(),
            pid: 999_999,
            http_addr: "127.0.0.1:49999".to_owned(),
            socket_path: None,
            token_file: None,
            started_at: "2026-01-01T00:00:00Z".to_owned(),
            fes_version: Some("0.1.0".to_owned()),
        },
    )
    .expect("seed dead pid");

    let mut handles = Vec::new();
    for i in 0..8u16 {
        let path = reg_path.clone();
        handles.push(std::thread::spawn(move || {
            register_daemon(
                &path,
                DaemonRegistryEntry {
                    library: format!("lib-{i}"),
                    cwd: format!("/tmp/work-{i}"),
                    pid: std::process::id(),
                    http_addr: format!("127.0.0.1:{}", 41000 + i),
                    socket_path: None,
                    token_file: None,
                    started_at: "2026-12-18T00:00:00Z".to_owned(),
                    fes_version: Some("0.1.0".to_owned()),
                },
            )
            .expect("concurrent register");
        }));
    }
    for h in handles {
        h.join().expect("thread join");
    }

    let raw = std::fs::read_to_string(&reg_path).expect("read daemons.json");
    let parsed: Value = serde_json::from_str(&raw).expect("valid json");
    assert_eq!(parsed["version"], 1);
    let daemons = parsed["daemons"].as_array().expect("daemons array");
    assert_eq!(
        daemons.len(),
        8,
        "all 8 live registrations kept and dead PID pruned: {parsed}"
    );
    assert!(
        daemons.iter().all(|d| d["library"] != "stale"),
        "dead PID should have been pruned"
    );

    unregister_daemon(&reg_path, std::process::id(), "127.0.0.1:41000").expect("unregister");
    let after: Value = serde_json::from_str(&std::fs::read_to_string(&reg_path).unwrap()).unwrap();
    assert_eq!(after["daemons"].as_array().unwrap().len(), 7);
}

#[cfg(unix)]
fn setup_software_kb_with_item(tmp: &Path, kb_dir: &Path, cache_dir: &Path) {
    let (init_code, _, init_err) = run_fes(
        tmp,
        cache_dir,
        &[("FES2_NO_DAEMON", "1")],
        &["init", kb_dir.to_str().unwrap(), "--template", "software"],
    );
    assert_eq!(init_code, 0, "init failed: {init_err}");
    let (cr_code, _, cr_err) = run_fes(
        kb_dir,
        cache_dir,
        &[("FES2_NO_DAEMON", "1")],
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "t-lease-1",
            "--title",
            "Lease SSE watch test",
            "-b",
            "Body text",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "-f",
            "priority=high",
        ],
    );
    assert_eq!(cr_code, 0, "create failed: {cr_err}");
}

#[cfg(unix)]
#[test]
fn out_of_band_cli_lease_emits_sse_and_daemons_json_auto_routes_cli() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("sw-kb");
    let cache_dir = tmp.path().join("cache");
    let state_dir = tmp.path().join("state");
    let tok_file = state_dir.join("serve.token");
    let reg_file = state_dir.join("daemons.json");
    let sock_file = tmp.path().join("fes2.sock");
    setup_software_kb_with_item(tmp.path(), &kb_dir, &cache_dir);

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(cache_dir.clone()),
        bind: "127.0.0.1:0".to_owned(),
        socket: Some(sock_file.clone()),
        token_file: Some(tok_file),
        sync_interval_ms: 60_000,
        authorizer: None,
    })
    .expect("start daemon");

    let reg_json: Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_file).expect("daemons.json")).unwrap();
    assert_eq!(reg_json["version"], 1);
    let entries = reg_json["daemons"].as_array().expect("daemons array");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["pid"], std::process::id());
    assert_eq!(entries[0]["socket_path"].as_str(), sock_file.to_str());

    let mut sse_reader = open_authenticated_sse(&daemon);
    let state_env = [("FES2_STATE_DIR", state_dir.to_str().unwrap())];

    let claim_start = Instant::now();
    let (cl_code, cl_json, cl_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &state_env,
        &[
            "--no-daemon",
            "queue",
            "claim",
            "t-lease-1",
            "--worker",
            "agent-oob",
            "--ttl",
            "300",
        ],
    );
    assert_eq!(cl_code, 0, "oob claim failed: {cl_err} / {cl_json}");
    let claimed_ev = read_sse_event(&mut sse_reader, "lease.changed", |v| {
        v["action"] == "claimed" && v["id"] == "t-lease-1"
    });
    assert_eq!(claimed_ev["worker_id"], "agent-oob");
    assert_eq!(claimed_ev["source"], "external_watch");
    assert!(claim_start.elapsed() < Duration::from_secs(2));

    let (rel_code, rel_json, rel_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &state_env,
        &[
            "--no-daemon",
            "queue",
            "release",
            "t-lease-1",
            "--worker",
            "agent-oob",
        ],
    );
    assert_eq!(rel_code, 0, "oob release failed: {rel_err} / {rel_json}");
    let released_ev = read_sse_event(&mut sse_reader, "lease.changed", |v| {
        v["action"] == "released" && v["id"] == "t-lease-1"
    });
    assert_eq!(released_ev["source"], "external_watch");

    let (auto_code, auto_json, auto_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &state_env,
        &[
            "queue",
            "claim",
            "t-lease-1",
            "--worker",
            "agent-autorouted",
            "--ttl",
            "300",
        ],
    );
    assert_eq!(
        auto_code, 0,
        "auto-routed claim failed: {auto_err} / {auto_json}"
    );
    let auto_ev = read_sse_event(&mut sse_reader, "lease.changed", |v| {
        v["action"] == "claimed" && v["id"] == "t-lease-1" && v["worker_id"] == "agent-autorouted"
    });
    assert!(
        auto_ev.get("source").is_none(),
        "expected direct RPC: {auto_ev}"
    );

    daemon.shutdown();
    let reg_after: Value =
        serde_json::from_str(&std::fs::read_to_string(&reg_file).unwrap()).unwrap();
    assert_eq!(reg_after["daemons"].as_array().unwrap().len(), 0);
}
