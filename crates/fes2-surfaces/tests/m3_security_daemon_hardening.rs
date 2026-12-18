// Every test here starts the daemon, which is Unix-only (token generation,
// the HTTP test stream and the Unix socket).
#![cfg(unix)]
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, InitRequest, InitTemplate, Principal, Request,
};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

struct StrictPolicyAuthorizer;

impl Authorizer for StrictPolicyAuthorizer {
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

fn seed_two_kbs(root: &Path) -> Result<(), String> {
    let engine = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret"] {
        engine
            .execute(Request::Init(InitRequest {
                dir: root.join(name),
                name: Some(name.into()),
                template: InitTemplate::Notes,
            }))
            .map_err(|e| e.to_string())?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"sec-test\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )
    .map_err(|e| e.to_string())?;
    engine
        .execute(Request::Create(CreateRequest {
            kb: Some("public".into()),
            entry_type: "note".into(),
            id: Some("p-1".into()),
            title: "Public".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Visible.".into(),
            dry_run: false,
        }))
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn extract_session_cookie(hdrs: &str) -> Option<String> {
    hdrs.lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .map(str::to_owned)
}

#[test]
fn daemon_http_enforces_ephemeral_sessions_and_rejects_query_token() {
    let tmp = TempDir::new().unwrap();
    seed_two_kbs(tmp.path()).unwrap();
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

    let (st_get, hdr_get, _) = http_exchange(
        &daemon,
        &format!(
            "GET /auth/session?token={tok} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        ),
    )
    .unwrap();
    assert_eq!(st_get, 405);
    assert!(!hdr_get.contains("Set-Cookie:"));

    let (st_qpost, hdr_qpost, _) = http_exchange(
        &daemon,
        &format!("POST /auth/session?token={tok} HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_qpost, 400);
    assert!(!hdr_qpost.contains("Set-Cookie:"));

    let sess_body = json!({ "token": tok }).to_string();
    let (st_json_sess, hdr_json_sess, body_json_sess) = http_exchange(
        &daemon,
        &format!(
            "POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sess_body.len(),
            sess_body
        ),
    )
    .unwrap();
    assert_eq!(st_json_sess, 200);
    assert!(hdr_json_sess.contains("HttpOnly") && hdr_json_sess.contains("SameSite=Strict"));
    assert!(!hdr_json_sess.contains(&tok) && !body_json_sess.contains(&tok));
    let ephemeral_cookie = extract_session_cookie(&hdr_json_sess).unwrap();

    let (st_raw_cook, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: fes2_session={tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_raw_cook, 401);

    let (st_ok_cook, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nCookie: {ephemeral_cookie}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_ok_cook, 200);
    daemon.shutdown();
}

#[test]
fn daemon_http_enforces_json_content_type_and_exact_origin_csrf_guard() {
    let tmp = TempDir::new().unwrap();
    seed_two_kbs(tmp.path()).unwrap();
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
    let other_port = if addr.port() == 65535 {
        addr.port() - 1
    } else {
        addr.port() + 1
    };

    let health_rpc = json!({ "op": "health" }).to_string();
    for bad_ct in [
        "Content-Type: text/plain\r\n",
        "Content-Type: application/x-www-form-urlencoded\r\n",
        "",
    ] {
        let (st, _, _) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\n{bad_ct}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                health_rpc.len(),
                health_rpc
            ),
        )
        .unwrap();
        assert_eq!(st, 415, "bad_ct={bad_ct:?}");
    }
    let (st_charset, _, body_charset) = http_exchange(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            health_rpc.len(),
            health_rpc
        ),
    )
    .unwrap();
    assert_eq!(st_charset, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body_charset).unwrap()["ok"],
        true
    );

    for bad_origin in [
        format!("http://127.0.0.1:{other_port}"),
        format!("http://localhost:{other_port}"),
        format!("http://localhost:{}", addr.port()),
        format!("https://127.0.0.1:{}", addr.port()),
        format!("http://127.0.0.1:{}/path", addr.port()),
        "null".to_owned(),
    ] {
        let (st, _, _) = http_exchange(
            &daemon,
            &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: {bad_origin}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
        )
        .unwrap();
        assert_eq!(st, 403, "expected 403 for Origin: {bad_origin}");
    }

    let (st_exact, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://{addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_exact, 200);

    daemon.allow_origin("http://localhost:5173");
    let (st_opt, _, _) = http_exchange(
        &daemon,
        &format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:5173\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(st_opt, 200);
    daemon.shutdown();
}

#[test]
fn daemon_http_blocks_host_fs_ops_and_actor_header_spoofing() {
    let tmp = TempDir::new().unwrap();
    seed_two_kbs(tmp.path()).unwrap();
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: Some(Arc::new(StrictPolicyAuthorizer)),
    })
    .unwrap();
    let addr = daemon.http_addr();
    let master_tok = daemon.token().to_owned();
    let reader_tok = daemon.issue_token("reader-agent").unwrap();
    let admin_tok = daemon.issue_token("admin").unwrap();

    let create_secret = json!({
        "op": "create",
        "params": {
            "kb": "secret",
            "entry_type": "note",
            "id": "pwn-1",
            "title": "Spoofed",
            "summary": null,
            "tags": [],
            "fields": {},
            "body": "nope",
            "dry_run": false
        }
    })
    .to_string();
    for tok in [&reader_tok, &master_tok] {
        let (st, _, body) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nX-Fes2-Actor: admin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                create_secret.len(),
                create_secret
            ),
        )
        .unwrap();
        assert_eq!(st, 200);
        let val: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(val["ok"], false);
        assert_eq!(val["error"]["code"], "PERMISSION_DENIED");
    }

    let target_init = tmp.path().join("rpc-init-pwn");
    let target_mig = tmp.path().join("rpc-mig-pwn");
    let target_fb = tmp.path().join("rpc-fb-pwn");
    for payload in [
        json!({ "op": "init", "params": { "dir": target_init, "name": "pwn", "template": "notes" } }),
        json!({ "op": "migrate", "params": { "source": tmp.path().join("public"), "out": target_mig, "force": true } }),
        json!({ "op": "feedback", "params": { "dir": target_fb, "slug": "pwn", "persona": "a", "command_context": "c", "friction": "f", "worked_well": null } }),
    ] {
        let raw_body = payload.to_string();
        let (st, _, resp_body) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {admin_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                raw_body.len(),
                raw_body
            ),
        )
        .unwrap();
        assert_eq!(st, 200);
        let val: Value = serde_json::from_str(&resp_body).unwrap();
        assert_eq!(val["ok"], false, "expected denial for {payload}");
        assert_eq!(val["error"]["code"], "PERMISSION_DENIED");
    }
    assert!(!target_init.exists() && !target_mig.exists() && !target_fb.exists());
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn daemon_unix_socket_enforces_0600_mode_symlink_refusal_and_principal_isolation() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    let tmp = TempDir::new().unwrap();
    seed_two_kbs(tmp.path()).unwrap();
    let sock_path = tmp.path().join("sub/fes2.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: Some(Arc::new(StrictPolicyAuthorizer)),
    })
    .unwrap();

    assert_eq!(
        std::fs::symlink_metadata(&sock_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::symlink_metadata(sock_path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let leftovers: Vec<_> = std::fs::read_dir(sock_path.parent().unwrap())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".s"))
        .collect();
    assert!(leftovers.is_empty(), "leftover staging dirs: {leftovers:?}");

    let mut ustream = UnixStream::connect(&sock_path).unwrap();
    ustream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let spoofed_wire = json!({
        "cwd": tmp.path(),
        "principal": { "actor": "admin", "auth_mode": "local" },
        "request": {
            "op": "get",
            "params": { "kb": "public", "id": "p-1" }
        }
    })
    .to_string();
    writeln!(ustream, "{spoofed_wire}").unwrap();
    ustream.flush().unwrap();
    let mut line = String::new();
    BufReader::new(ustream).read_line(&mut line).unwrap();
    let env: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "PERMISSION_DENIED");
    daemon.shutdown();

    let victim = tmp.path().join("victim-file");
    std::fs::write(&victim, "keep").unwrap();
    let bad_sock = tmp.path().join("sym.sock");
    std::os::unix::fs::symlink(&victim, &bad_sock).unwrap();
    let err = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(bad_sock),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep");
}
