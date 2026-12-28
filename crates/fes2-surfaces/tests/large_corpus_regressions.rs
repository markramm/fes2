#![cfg(unix)]

use crate::common;

use crate::common::wait_for_connections;
use common::isolated_command;
use fes2_engine::Engine;
use fes2_model::{InitRequest, InitTemplate, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::Value;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn read_all_unix(stream: &mut UnixStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    buf
}

fn read_all_tcp(stream: &mut TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    buf
}

fn open_sse_and_drain_connected(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    host: &str,
    tok: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
    let mut stream = daemon.open_http_pair_stream()?;
    let req = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut status = String::new();
    reader.read_line(&mut status)?;
    if !status.starts_with("HTTP/1.1 200 OK") {
        return Err(format!("expected 200 OK on SSE, got: {status}").into());
    }
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.contains(": connected") {
            break;
        }
    }
    Ok((stream, reader))
}

#[test]
fn daemon_clamps_sse_below_connections_cleans_up_subscribers_and_marks_unix_overload_retryable(
) -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("s3d".into()),
            template: InitTemplate::Notes,
        }))?;

    let sock_path = tmp.path().join("daemon.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("token")),
        sync_interval_ms: 500,
        authorizer: None,
    })?;
    // Even if caller asks for max_sse >= max_connections, it clamps to max_connections - 1 (1).
    daemon.set_concurrency_limits(2, 5);

    let host = daemon.http_addr().to_string();
    let tok = daemon.token().to_owned();

    // 1. Open SSE stream (slot 1 of 2; SSE slot 1 of 1)
    let (sse1, sse1_reader) = open_sse_and_drain_connected(&daemon, &host, &tok)?;
    assert_eq!(daemon.active_sse_subscribers(), 1);
    assert_eq!(daemon.registered_sse_subscribers(), 1);

    // 2. Second SSE stream rejected with 503 because max_sse clamped to 1
    let mut sse2 = daemon.open_http_pair_stream()?;
    let sse_req = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );
    sse2.write_all(sse_req.as_bytes())?;
    sse2.flush()?;
    let resp_sse2 = read_all_unix(&mut sse2);
    assert!(
        resp_sse2.starts_with("HTTP/1.1 503 Service Unavailable"),
        "got: {resp_sse2}"
    );
    wait_for_connections(&daemon, 1);

    // 3. Real TCP HTTP health check succeeds on remaining non-SSE slot (proves set_nonblocking(false))
    let mut tcp = TcpStream::connect(daemon.http_addr())?;
    let health_req = format!(
        "GET /api/v2/health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );
    tcp.write_all(health_req.as_bytes())?;
    tcp.flush()?;
    let tcp_resp = read_all_tcp(&mut tcp);
    assert!(
        tcp_resp.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK over TCP, got: {tcp_resp}"
    );

    // 4. Saturate connection cap (2) and check Unix socket overload returns retryable=true
    wait_for_connections(&daemon, 1);
    let held = daemon.open_http_pair_stream()?;
    wait_for_connections(&daemon, 2);

    let mut unix_client = UnixStream::connect(&sock_path)?;
    let unix_resp = read_all_unix(&mut unix_client);
    let parsed: Value = serde_json::from_str(unix_resp.trim())?;
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["error"]["retryable"], true);
    drop(held);

    // 5. Disconnect SSE1 and shut down -> SsePermit Drop removes subscriber cleanly (zero leak)
    drop(sse1_reader);
    drop(sse1);
    daemon.shutdown();
    Ok(())
}

#[test]
fn cli_query_and_tags_reject_invalid_until_date() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("cli_dates");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("clid".into()),
            template: InitTemplate::Notes,
        }))?;
    std::fs::write(
        kb_dir.join("a.md"),
        "---\nid: a\ntitle: A\ntype: note\ndate: 2026-04-01\ntags: [t1]\n---\nBody.\n",
    )?;

    let bin = env!("CARGO_BIN_EXE_fes");
    for args in [
        &["query", "--until", "not-a-date", "--json"][..],
        &["tags", "--until", "not-a-date", "--json"][..],
    ] {
        let out = isolated_command(bin)
            .current_dir(&kb_dir)
            .env_remove("FES2_LIBRARY")
            .env_remove("FES2_CONFIG")
            .env("FES2_CACHE_DIR", &cache_dir)
            .args(args)
            .output()?;
        assert!(
            !out.status.success(),
            "expected non-zero exit for {args:?}, stdout={}",
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr_json: Value = serde_json::from_slice(&out.stderr)?;
        assert_eq!(stderr_json["error"]["code"], "INVALID_ARGUMENT");
    }
    Ok(())
}
