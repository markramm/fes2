// Every test here starts the daemon, which is Unix-only (token generation,
// the HTTP test stream and the Unix socket).
#![cfg(unix)]
use fes2_engine::{Authorizer, Engine};
use fes2_model::{Capability, ErrorCode, InitRequest, InitTemplate, Principal, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

struct TwoActorAuthorizer;

impl Authorizer for TwoActorAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "public" && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

fn http_exchange(daemon: &DaemonHandle, raw: &str) -> Result<(u16, String, String), String> {
    let mut stream = daemon
        .open_http_pair_stream()
        .map_err(|e| format!("pair connect: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(raw.as_bytes())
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
        .ok_or_else(|| format!("bad HTTP status line: {hdrs}"))?;
    Ok((status, hdrs.to_owned(), body.to_owned()))
}

fn extract_cookie(hdrs: &str) -> Option<String> {
    hdrs.lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .map(str::to_owned)
}

fn seed_public_kb(root: &Path) -> Result<(), String> {
    Engine::new(root)
        .with_cache_dir(root.join("cache"))
        .execute(Request::Init(InitRequest {
            dir: root.join("public"),
            name: Some("public".into()),
            template: InitTemplate::Notes,
        }))
        .map_err(|e| e.to_string())?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"s3\"\n[kbs]\npublic = \"public\"\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[test]
fn http_header_hardening_case_insensitive_bearer_duplicate_headers_and_ux_messages() {
    let tmp = TempDir::new().unwrap();
    seed_public_kb(tmp.path()).unwrap();
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    // 1. Case-insensitive Bearer scheme (RFC 9110) works.
    let (st_upper, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: BEARER {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_upper, 200);

    // 2. Multiple Cookie headers are joined with "; ".
    let (st_sess, hdr_sess, _) = http_exchange(
        &daemon,
        &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: bEaReR {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_sess, 200);
    let cookie = extract_cookie(&hdr_sess).unwrap();
    let (st_multi_cookie, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: other=1\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_multi_cookie, 200);

    // 3. Duplicate Host / Origin / Content-Length headers return 400.
    for dup_req in [
        format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
        format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nOrigin: http://{addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
        format!("POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 2\r\nContent-Length: 2\r\nContent-Type: application/json\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n{{}}"),
    ] {
        let (st, _, body) = http_exchange(&daemon, &dup_req).unwrap();
        assert_eq!(st, 400, "expected 400 for duplicate header, body={body}");
        assert!(body.contains("duplicate"), "body={body}");
    }

    // 4. Hallway UX polish: 403 Origin names expected origin; 405 interpolates method; 401 on POST /auth/session says bearer token.
    let (st_orig, _, body_orig) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://127.0.0.1:1\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_orig, 403);
    assert!(
        body_orig.contains(&format!("expected 'http://{addr}'")),
        "{body_orig}"
    );

    let (st_put, _, body_put) = http_exchange(
        &daemon,
        &format!("PUT /auth/session HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_put, 405);
    assert!(body_put.contains("PUT /auth/session"), "{body_put}");

    let (st_unauth, _, body_unauth) = http_exchange(
        &daemon,
        &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_unauth, 401);
    assert!(
        body_unauth.contains("missing or invalid bearer token") && !body_unauth.contains("cookie"),
        "{body_unauth}"
    );
    daemon.shutdown();

    // 5. `fes serve --help` mentions FES2_DAEMON_SOCKET.
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .args(["serve", "--help"])
        .env("FES2_CACHE_DIR", tmp.path().join("cache"))
        .env("FES2_NO_DAEMON", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("FES2_DAEMON_SOCKET"), "{help}");
}

#[test]
fn per_actor_session_cap_evicts_own_oldest_without_evicting_other_actors() {
    let tmp = TempDir::new().unwrap();
    seed_public_kb(tmp.path()).unwrap();
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: Some(Arc::new(TwoActorAuthorizer)),
    })
    .unwrap();
    let addr = daemon.http_addr();
    let admin_tok = daemon.issue_token("admin").unwrap();
    let reader_tok = daemon.issue_token("reader-agent").unwrap();

    // Admin mints one session first.
    let (st_a, hdr_a, _) = http_exchange(
        &daemon,
        &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {admin_tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_a, 200);
    let admin_cookie = extract_cookie(&hdr_a).unwrap();

    // Reader floods 35 sessions (> MAX_SESSIONS_PER_ACTOR = 32).
    let mut reader_cookies = Vec::new();
    for _ in 0..35 {
        let (st, hdr, _) = http_exchange(
            &daemon,
            &format!("POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {reader_tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(st, 200);
        reader_cookies.push(extract_cookie(&hdr).unwrap());
    }

    // Reader's oldest session was evicted; reader's newest still works; admin's session is untouched.
    let (st_old_r, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: {}\r\nConnection: close\r\n\r\n", reader_cookies[0]),
    )
    .unwrap();
    assert_eq!(st_old_r, 401);

    let (st_new_r, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: {}\r\nConnection: close\r\n\r\n", reader_cookies[34]),
    )
    .unwrap();
    assert_eq!(st_new_r, 200);

    let (st_admin_still, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: {admin_cookie}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_admin_still, 200);
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn unix_socket_rejects_host_ops_and_symlink_token_or_parent_dir() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;

    let tmp = TempDir::new().unwrap();
    seed_public_kb(tmp.path()).unwrap();

    // 1. Symlink token file is refused without overwriting victim.
    let victim = tmp.path().join("victim.txt");
    std::fs::write(&victim, "keep-secret").unwrap();
    let sym_token = tmp.path().join("sym.token");
    std::os::unix::fs::symlink(&victim, &sym_token).unwrap();
    let err_tok = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(sym_token),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .err()
    .unwrap();
    assert_eq!(err_tok.code, ErrorCode::InvalidArgument);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep-secret");

    // 2. Symlink parent directory for Unix socket is refused.
    let real_dir = tmp.path().join("real-dir");
    std::fs::create_dir_all(&real_dir).unwrap();
    let sym_dir = tmp.path().join("sym-dir");
    std::os::unix::fs::symlink(&real_dir, &sym_dir).unwrap();
    let err_dir = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sym_dir.join("fes2.sock")),
        token_file: Some(tmp.path().join("ok.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .err()
    .unwrap();
    assert_eq!(err_dir.code, ErrorCode::InvalidArgument);

    // 3. Even under default AllowAllAuthorizer, Unix socket rejects Init/Migrate/Feedback server-side.
    let sock_path = tmp.path().join("fes2.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("ok.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let pwn_dir = tmp.path().join("unix-pwn");
    for req in [
        json!({ "op": "init", "params": { "dir": pwn_dir, "name": "pwn", "template": "notes" } }),
        json!({ "op": "migrate", "params": { "source": tmp.path().join("public"), "out": pwn_dir, "force": true } }),
        json!({ "op": "feedback", "params": { "dir": pwn_dir, "slug": "p", "persona": "a", "command_context": "c", "friction": "f", "worked_well": null } }),
    ] {
        let mut stream = UnixStream::connect(&sock_path).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let wire = json!({ "cwd": tmp.path(), "request": req }).to_string();
        writeln!(stream, "{wire}").unwrap();
        stream.flush().unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).unwrap();
        let env: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(env["ok"], false, "expected unix host-op denial for {req}");
        assert_eq!(env["error"]["code"], "PERMISSION_DENIED");
    }
    assert!(!pwn_dir.exists());
    daemon.shutdown();
}
