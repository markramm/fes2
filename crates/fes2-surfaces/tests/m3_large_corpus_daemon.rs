#![cfg(unix)]

use fes2_engine::Engine;
use fes2_model::{CreateRequest, InitRequest, InitTemplate, OrientRequest, QueryRequest, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::Value;
use std::collections::BTreeMap;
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

fn split_http_status_and_json(raw: &str) -> Result<(&str, Value), String> {
    let (head, body) = raw
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("malformed HTTP response: {raw}"))?;
    let status_line = head.lines().next().unwrap_or("");
    let json: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    Ok((status_line, json))
}

fn post_rpc_over_pair(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    req: &Request,
) -> Result<(String, Value), String> {
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    let host = daemon.http_addr().to_string();
    let tok = daemon.token();
    let http_req = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let mut stream = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    stream
        .write_all(http_req.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let raw = read_http_response(&mut stream);
    let (status, json) = split_http_status_and_json(&raw)?;
    Ok((status.to_owned(), json))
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
        cache_dir: Some(tmp.path().join("cache")),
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

fn open_sse_connected(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    sse_req: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
    let mut sse = daemon.open_http_pair_stream()?;
    sse.write_all(sse_req.as_bytes())?;
    sse.flush()?;
    let mut reader = BufReader::new(sse.try_clone()?);
    let mut status = String::new();
    reader.read_line(&mut status)?;
    assert!(
        status.starts_with("HTTP/1.1 200 OK"),
        "expected SSE 200 OK, got: {status}"
    );
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.contains(": connected") {
            break;
        }
    }
    Ok((sse, reader))
}

fn assert_saturation_503_and_unix_overflow(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    sse_req: &str,
    sock_path: &std::path::Path,
) -> TestResult {
    let mut sse_over = daemon.open_http_pair_stream()?;
    sse_over.write_all(sse_req.as_bytes())?;
    sse_over.flush()?;
    let sse_over_raw = read_http_response(&mut sse_over);
    assert!(sse_over_raw.contains("Retry-After: 1"));
    assert!(sse_over_raw.contains("Content-Type: application/json"));
    let (sse_status, sse_json) = split_http_status_and_json(&sse_over_raw)?;
    assert!(sse_status.starts_with("HTTP/1.1 503 Service Unavailable"));
    assert!(sse_json["error"]
        .as_str()
        .unwrap_or("")
        .contains("SSE subscriber limit"));
    assert_eq!(daemon.active_sse_subscribers(), 1);

    let held1 = daemon.open_http_pair_stream()?;
    let held2 = daemon.open_http_pair_stream()?;
    for _ in 0..40 {
        if daemon.active_connections() == 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    assert_eq!(daemon.active_connections(), 3);

    let mut http_over = daemon.open_http_pair_stream()?;
    let http_over_raw = read_http_response(&mut http_over);
    let (http_status, http_json) = split_http_status_and_json(&http_over_raw)?;
    assert!(http_status.starts_with("HTTP/1.1 503 Service Unavailable"));
    assert!(http_json["error"]
        .as_str()
        .unwrap_or("")
        .contains("connection limit"));

    let unix_over = UnixStream::connect(sock_path)?;
    unix_over.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut unix_line = String::new();
    BufReader::new(&unix_over).read_line(&mut unix_line)?;
    let unix_env: Value = serde_json::from_str(&unix_line)?;
    assert_eq!(unix_env["ok"], false);
    assert_eq!(unix_env["error"]["code"], "IO_ERROR");
    assert!(unix_env["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("connection limit"));

    drop(held1);
    drop(held2);
    for _ in 0..60 {
        if daemon.active_connections() == 1 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(daemon.active_connections(), 1);
    Ok(())
}

#[test]
fn daemon_503_backpressure_recovers_permits_and_serves_concurrent_canonical_envelopes() -> TestResult
{
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir)?;
    Engine::new(&kb_dir)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("recover".into()),
            template: InitTemplate::Notes,
        }))?;

    let sock_path = tmp.path().join("daemon.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("token")),
        sync_interval_ms: 500,
        authorizer: None,
    })?;
    daemon.set_concurrency_limits(3, 1);

    let host = daemon.http_addr().to_string();
    let tok = daemon.token().to_owned();
    let sse_req = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
    );

    let (sse1, sse1_reader) = open_sse_connected(&daemon, &sse_req)?;
    assert_eq!(daemon.active_sse_subscribers(), 1);

    assert_saturation_503_and_unix_overflow(&daemon, &sse_req, &sock_path)?;

    // Run genuinely concurrent read requests across 2 available slots (since sse1 holds 1 of 3).
    let (orient_res, query_res) = std::thread::scope(|s| {
        let h1 =
            s.spawn(|| post_rpc_over_pair(&daemon, &Request::Orient(OrientRequest::default())));
        let h2 = s.spawn(|| post_rpc_over_pair(&daemon, &Request::Query(QueryRequest::default())));
        (h1.join(), h2.join())
    });
    let (s_orient, j_orient) = orient_res.map_err(|_| "orient thread panicked")??;
    assert!(s_orient.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(j_orient["ok"], true);
    assert_eq!(j_orient["kind"], "orient");

    let (s_query, j_query) = query_res.map_err(|_| "query thread panicked")??;
    assert!(s_query.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(j_query["ok"], true);
    assert_eq!(j_query["kind"], "query");

    // Drop sse1 and broadcast a create event so handle_sse observes EOF and releases SsePermit,
    // then confirm a new SSE subscriber acquires the freed permit cleanly.
    drop(sse1_reader);
    drop(sse1);
    let (s_create, j_create) = post_rpc_over_pair(
        &daemon,
        &Request::Create(CreateRequest {
            kb: None,
            id: Some("post-recovery".into()),
            title: "Post Recovery".into(),
            entry_type: "note".into(),
            summary: None,
            tags: vec![],
            fields: BTreeMap::new(),
            body: "Recovered after 503.".into(),
            dry_run: false,
        }),
    )?;
    assert!(s_create.starts_with("HTTP/1.1 200 OK"));
    assert_eq!(j_create["ok"], true);

    for _ in 0..60 {
        if daemon.active_sse_subscribers() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(daemon.active_sse_subscribers(), 0);

    let (sse_recovered, rec_reader) = open_sse_connected(&daemon, &sse_req)?;
    assert_eq!(daemon.active_sse_subscribers(), 1);

    drop(rec_reader);
    drop(sse_recovered);
    daemon.shutdown();
    Ok(())
}
