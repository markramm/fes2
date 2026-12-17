#![cfg(unix)]

use fes2_engine::Engine;
use fes2_model::{InitRequest, InitTemplate, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn read_http_response(stream: &mut UnixStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let mut buf = String::new();
    let _ = stream.read_to_string(&mut buf);
    buf
}

#[test]
fn daemon_bounds_concurrent_connections_and_sse_subscribers_with_503() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("bound".into()),
            template: InitTemplate::Notes,
        }))?;

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("token")),
        sync_interval_ms: 500,
        authorizer: None,
    })?;
    daemon.set_concurrency_limits(2, 1);

    let host = daemon.http_addr().to_string();
    let tok = daemon.token().to_owned();

    // 1. Open first SSE stream -> succeeds (active_connections = 1, active_sse = 1)
    let mut sse1 = daemon.open_http_pair_stream()?;
    let sse_req = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );
    sse1.write_all(sse_req.as_bytes())?;
    sse1.flush()?;
    let mut sse1_reader = BufReader::new(sse1.try_clone()?);
    let mut status_line = String::new();
    sse1_reader.read_line(&mut status_line)?;
    assert!(
        status_line.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK on first SSE, got: {status_line}"
    );
    loop {
        let mut line = String::new();
        sse1_reader.read_line(&mut line)?;
        if line.contains(": connected") {
            break;
        }
    }
    assert_eq!(daemon.active_sse_subscribers(), 1);

    // 2. Open second SSE stream -> exceeds max_sse_subscribers=1 -> 503 Service Unavailable
    let mut sse2 = daemon.open_http_pair_stream()?;
    sse2.write_all(sse_req.as_bytes())?;
    sse2.flush()?;
    let resp_sse2 = read_http_response(&mut sse2);
    assert!(
        resp_sse2.starts_with("HTTP/1.1 503 Service Unavailable"),
        "expected 503 on SSE overflow, got: {resp_sse2}"
    );
    assert!(resp_sse2.contains("SSE subscriber limit"));

    // 3. Hold a second connection open -> saturates max_connections=2
    let held_conn = daemon.open_http_pair_stream()?;
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(daemon.active_connections(), 2);

    // 4. Third connection -> immediately rejected with 503 Service Unavailable
    let mut overflow_conn = daemon.open_http_pair_stream()?;
    let resp_overflow = read_http_response(&mut overflow_conn);
    assert!(
        resp_overflow.starts_with("HTTP/1.1 503 Service Unavailable"),
        "expected 503 on connection saturation, got: {resp_overflow}"
    );
    assert!(resp_overflow.contains("Retry-After: 1"));

    // 5. Release held connection -> slot frees up and /api/v2/health returns 200 OK
    drop(held_conn);
    for _ in 0..40 {
        if daemon.active_connections() < 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    let mut health_conn = daemon.open_http_pair_stream()?;
    let health_req = format!(
        "GET /api/v2/health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );
    health_conn.write_all(health_req.as_bytes())?;
    health_conn.flush()?;
    let health_resp = read_http_response(&mut health_conn);
    assert!(
        health_resp.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK after slot released, got: {health_resp}"
    );

    drop(sse1_reader);
    drop(sse1);
    daemon.shutdown();
    Ok(())
}
