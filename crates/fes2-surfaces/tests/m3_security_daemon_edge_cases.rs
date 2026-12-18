// Every test here starts the daemon, which is Unix-only (token generation,
// the HTTP test stream and the Unix socket).
#![cfg(unix)]
use fes2_engine::{Authorizer, Engine};
use fes2_model::{Capability, CreateRequest, InitRequest, InitTemplate, Principal, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

struct UnixReadOnlyPolicyAuthorizer;

impl Authorizer for UnixReadOnlyPolicyAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" | "unix-local" => kb == "public" && matches!(cap, Capability::Read),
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
        "library = \"sec-edge\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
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
fn daemon_http_accepts_uppercase_json_ct_and_blocks_auth_session_edge_cases() {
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

    let (st_get_noq, hdr_get_noq, _) = http_exchange(
        &daemon,
        &format!(
            "GET /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
        ),
    )
    .unwrap();
    assert_eq!(st_get_noq, 405);
    assert!(hdr_get_noq.contains("Allow: POST") && !hdr_get_noq.contains("Set-Cookie:"));

    let (st_q_hdr, hdr_q_hdr, _) = http_exchange(
        &daemon,
        &format!(
            "POST /auth/session?token={tok} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    )
    .unwrap();
    assert_eq!(st_q_hdr, 400);
    assert!(!hdr_q_hdr.contains("Set-Cookie:"));

    let sess_body = json!({ "token": tok }).to_string();
    let (st_sess_ct, _, _) = http_exchange(
        &daemon,
        &format!(
            "POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            sess_body.len(),
            sess_body
        ),
    )
    .unwrap();
    assert_eq!(st_sess_ct, 415);

    let health_rpc = json!({ "op": "health" }).to_string();
    for ok_ct in ["APPLICATION/JSON", "APPLICATION/JSON; charset=UTF-8"] {
        let (st, _, body) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: {ok_ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                health_rpc.len(),
                health_rpc
            ),
        )
        .unwrap();
        assert_eq!(st, 200, "ok_ct={ok_ct}");
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ok"], true);
    }

    let mcp_ping =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }).to_string();
    for bad_ct in ["Content-Type: text/plain\r\n", ""] {
        let (st, _, _) = http_exchange(
            &daemon,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\n{bad_ct}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                mcp_ping.len(),
                mcp_ping
            ),
        )
        .unwrap();
        assert_eq!(st, 415);
    }
    let (st_mcp_ok, _, _) = http_exchange(
        &daemon,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: APPLICATION/JSON\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mcp_ping.len(),
            mcp_ping
        ),
    )
    .unwrap();
    assert_eq!(st_mcp_ok, 200);
    daemon.shutdown();
}

#[test]
fn daemon_http_blocks_cookie_csrf_posts_and_default_mode_host_ops() {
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

    let (_, hdr_sess, _) = http_exchange(
        &daemon,
        &format!(
            "POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    )
    .unwrap();
    let cookie = extract_session_cookie(&hdr_sess).unwrap();

    let csrf_create = json!({
        "op": "create",
        "params": {
            "kb": "public", "entry_type": "note", "id": "csrf-1", "title": "CSRF",
            "summary": null, "tags": [], "fields": {}, "body": "no", "dry_run": false
        }
    })
    .to_string();
    for bad_origin in [
        format!("http://127.0.0.1:{other_port}"),
        format!("http://localhost:{}", addr.port()),
        "null".to_owned(),
    ] {
        let (st, _, _) = http_exchange(
            &daemon,
            &format!(
                "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nOrigin: {bad_origin}\r\nCookie: {cookie}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                csrf_create.len(),
                csrf_create
            ),
        )
        .unwrap();
        assert_eq!(st, 403, "expected 403 for CSRF POST Origin={bad_origin}");
    }
    assert!(!tmp.path().join("public/csrf-1.md").exists());

    let t_init = tmp.path().join("def-init");
    let t_mig = tmp.path().join("def-mig");
    let t_fb = tmp.path().join("def-fb");
    for auth_hdr in [
        format!("Authorization: Bearer {tok}"),
        format!("Cookie: {cookie}"),
    ] {
        for payload in [
            json!({ "op": "init", "params": { "dir": t_init, "name": "x", "template": "notes" } }),
            json!({ "op": "migrate", "params": { "source": tmp.path().join("public"), "out": t_mig, "force": true } }),
            json!({ "op": "feedback", "params": { "dir": t_fb, "slug": "x", "persona": "a", "command_context": "c", "friction": "f", "worked_well": null } }),
        ] {
            let body_s = payload.to_string();
            let (st, _, resp) = http_exchange(
                &daemon,
                &format!(
                    "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\n{auth_hdr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body_s.len(),
                    body_s
                ),
            )
            .unwrap();
            assert_eq!(st, 200);
            let val: Value = serde_json::from_str(&resp).unwrap();
            assert_eq!(val["ok"], false);
            assert_eq!(val["error"]["code"], "PERMISSION_DENIED");
        }
    }
    assert!(!t_init.exists() && !t_mig.exists() && !t_fb.exists());
    daemon.shutdown();
}

#[test]
fn daemon_policy_auth_pins_cookie_mcp_and_unix_principals() {
    let tmp = TempDir::new().unwrap();
    seed_two_kbs(tmp.path()).unwrap();
    let sock_path = tmp.path().join("policy.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: Some(Arc::new(UnixReadOnlyPolicyAuthorizer)),
    })
    .unwrap();
    let addr = daemon.http_addr();
    let reader_tok = daemon.issue_token("reader-agent").unwrap();

    let get_pub = json!({ "op": "get", "params": { "kb": "public", "id": "p-1" } }).to_string();
    let (st_ok, _, body_ok) = http_exchange(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {reader_tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            get_pub.len(),
            get_pub
        ),
    )
    .unwrap();
    assert_eq!(st_ok, 200);
    assert_eq!(serde_json::from_str::<Value>(&body_ok).unwrap()["ok"], true);

    let (_, hdr_sess, _) = http_exchange(
        &daemon,
        &format!(
            "POST /auth/session HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {reader_tok}\r\nX-Fes2-Actor: admin\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ),
    )
    .unwrap();
    let reader_cookie = extract_session_cookie(&hdr_sess).unwrap();

    let create_pub = json!({
        "op": "create",
        "params": {
            "kb": "public", "entry_type": "note", "id": "esc-1", "title": "Esc",
            "summary": null, "tags": [], "fields": {}, "body": "no", "dry_run": false
        }
    })
    .to_string();
    let (st_esc, _, body_esc) = http_exchange(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nCookie: {reader_cookie}\r\nX-Fes2-Actor: admin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            create_pub.len(),
            create_pub
        ),
    )
    .unwrap();
    assert_eq!(st_esc, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body_esc).unwrap()["error"]["code"],
        "PERMISSION_DENIED"
    );

    let mcp_create = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "kb_create",
            "arguments": { "kb": "secret", "entry_type": "note", "title": "Nope", "body": "no" }
        }
    })
    .to_string();
    let (st_mcp, _, body_mcp) = http_exchange(
        &daemon,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {reader_tok}\r\nX-Fes2-Actor: admin\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            mcp_create.len(),
            mcp_create
        ),
    )
    .unwrap();
    assert_eq!(st_mcp, 200);
    assert_eq!(
        serde_json::from_str::<Value>(&body_mcp).unwrap()["result"]["isError"],
        true
    );

    #[cfg(unix)]
    assert_unix_policy_isolation(&sock_path, tmp.path()).unwrap();
    daemon.shutdown();
}

#[cfg(unix)]
fn send_unix_spoofed(sock_path: &Path, cwd: &Path, req: Value) -> Result<Value, String> {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixStream;

    let mut u = UnixStream::connect(sock_path).map_err(|e| e.to_string())?;
    u.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let wire = json!({
        "cwd": cwd,
        "principal": { "actor": "admin", "auth_mode": "local" },
        "request": req
    })
    .to_string();
    writeln!(u, "{wire}").map_err(|e| e.to_string())?;
    u.flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(u)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn assert_unix_policy_isolation(sock_path: &Path, cwd: &Path) -> Result<(), String> {
    let ok_resp = send_unix_spoofed(
        sock_path,
        cwd,
        json!({ "op": "get", "params": { "kb": "public", "id": "p-1" } }),
    )?;
    if ok_resp["ok"] != true {
        return Err(format!("expected unix-local read to succeed: {ok_resp}"));
    }
    for denied_req in [
        json!({
            "op": "create",
            "params": {
                "kb": "public", "entry_type": "note", "id": "u-1", "title": "No",
                "summary": null, "tags": [], "fields": {}, "body": "no", "dry_run": false
            }
        }),
        json!({ "op": "get", "params": { "kb": "secret", "id": "s-1" } }),
        json!({ "op": "init", "params": { "dir": cwd.join("u-init"), "name": "no", "template": "notes" } }),
    ] {
        let resp = send_unix_spoofed(sock_path, cwd, denied_req)?;
        if resp["ok"] != false || resp["error"]["code"] != "PERMISSION_DENIED" {
            return Err(format!("expected PERMISSION_DENIED, got: {resp}"));
        }
    }
    Ok(())
}
