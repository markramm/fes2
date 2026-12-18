#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, Principal,
    QueryRequest, Request, RpcEnvelope,
};
use fes2_surfaces::daemon::{start_daemon, start_daemon_with_origins, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

struct PublicReaderAuthorizer;

impl Authorizer for PublicReaderAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => matches!(kb, "public" | "docs-ro") && matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

struct ChildKillGuard(Child);

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn req_http_host(
    daemon: &DaemonHandle,
    method_path: &str,
    host_hdr: &str,
    extra_hdrs: &str,
    body: Option<&str>,
) -> Result<(u16, String, String), String> {
    let raw = match body {
        Some(b) => format!(
            "{method_path} HTTP/1.1\r\nHost: {host_hdr}\r\n{extra_hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method_path} HTTP/1.1\r\nHost: {host_hdr}\r\n{extra_hdrs}Connection: close\r\n\r\n"
        ),
    };
    let mut s = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    s.write_all(raw.as_bytes()).map_err(|e| e.to_string())?;
    s.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    s.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, resp_body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let st = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status: {hdrs}"))?;
    Ok((st, hdrs.to_owned(), resp_body.to_owned()))
}

fn req_http(
    daemon: &DaemonHandle,
    method_path: &str,
    extra_hdrs: &str,
    body: Option<&str>,
) -> Result<(u16, String, String), String> {
    let host = daemon.http_addr().to_string();
    req_http_host(daemon, method_path, &host, extra_hdrs, body)
}

fn seed_three_kbs(root: &Path) -> TestResult {
    let eng = Engine::new(root).with_cache_dir(root.join("cache"));
    eng.execute(Request::Init(InitRequest {
        dir: root.join("public"),
        name: Some("public".into()),
        template: InitTemplate::Software,
    }))?;
    eng.execute(Request::Init(InitRequest {
        dir: root.join("secret"),
        name: Some("secret".into()),
        template: InitTemplate::Notes,
    }))?;
    eng.execute(Request::Init(InitRequest {
        dir: root.join("docs-ro"),
        name: Some("docs-ro".into()),
        template: InitTemplate::Notes,
    }))?;
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"wave-c-ui\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\ndocs-ro = { path = \"docs-ro\", read_only = true }\n",
    )?;
    let mut task_fields = BTreeMap::new();
    task_fields.insert("kind".into(), json!("feature"));
    task_fields.insert("status".into(), json!("accepted"));
    eng.execute(Request::Create(CreateRequest {
        kb: Some("public".into()),
        entry_type: "backlog_item".into(),
        id: Some("task-ui-1".into()),
        title: "UI Seam Polish".into(),
        summary: Some("First backlog item".into()),
        tags: vec!["m4".into()],
        fields: task_fields,
        body: "Task one body.".into(),
        dry_run: false,
    }))?;
    eng.execute(Request::Create(CreateRequest {
        kb: Some("secret".into()),
        entry_type: "note".into(),
        id: Some("sec-seed".into()),
        title: "Classified Seed".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Restricted prose.".into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn daemon_cfg(root: &Path, authorizer: Option<Arc<dyn Authorizer>>) -> DaemonConfig {
    DaemonConfig {
        cwd: root.to_path_buf(),
        cache_dir: Some(root.join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(root.join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer,
    }
}

#[test]
fn cors_preflight_allows_x_fes2_token_webview_origins_and_cookie_guidance() -> TestResult {
    let tmp = TempDir::new()?;
    seed_three_kbs(tmp.path())?;
    let daemon = start_daemon_with_origins(
        daemon_cfg(tmp.path(), None),
        &[
            "http://localhost:5173".into(),
            "tauri://localhost".into(),
            "http://tauri.localhost:1420".into(),
        ],
    )?;
    let tok = daemon.token().to_owned();

    for orig in [
        "http://localhost:5173",
        "tauri://localhost",
        "http://tauri.localhost:1420",
    ] {
        let (st, hdrs, _) = req_http(
            &daemon,
            "OPTIONS /api/v2/rpc",
            &format!("Origin: {orig}\r\n"),
            None,
        )?;
        assert_eq!(st, 204);
        assert!(hdrs.contains(&format!("Access-Control-Allow-Origin: {orig}\r\n")));
        assert!(hdrs.contains(
            "Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID, X-Fes2-Token\r\n"
        ));
    }

    // Authenticated requests using X-Fes2-Token + allowlisted Origin succeed.
    let xhdrs = format!("Origin: http://localhost:5173\r\nX-Fes2-Token: {tok}\r\n");
    let (st_w, hdrs_w, body_w) = req_http(&daemon, "GET /api/v2/whoami", &xhdrs, None)?;
    assert_eq!(st_w, 200);
    assert!(hdrs_w.contains("Access-Control-Allow-Origin: http://localhost:5173\r\n"));
    assert_eq!(serde_json::from_str::<Value>(&body_w)?["ok"], true);

    // Cross-hostname localhost -> 127.0.0.1 session exchange preserves SameSite=Strict and warns.
    let (st_s, hdrs_s, body_s) = req_http(&daemon, "POST /auth/session", &xhdrs, Some(""))?;
    assert_eq!(st_s, 200);
    assert!(hdrs_s.contains("HttpOnly") && hdrs_s.contains("SameSite=Strict"));
    let sess_val: Value = serde_json::from_str(&body_s)?;
    assert!(sess_val["cookie_warning"]
        .as_str()
        .is_some_and(|w| w.contains("SameSite=Strict")));
    assert!(!body_s.contains(&tok));

    // Same-hostname 127.0.0.1 -> 127.0.0.1 session exchange omits cookie_warning.
    let bound_orig = format!("http://{}", daemon.http_addr());
    let (_, _, body_same) = req_http(
        &daemon,
        "POST /auth/session",
        &format!("Origin: {bound_orig}\r\nX-Fes2-Token: {tok}\r\n"),
        Some(""),
    )?;
    assert!(serde_json::from_str::<Value>(&body_same)?
        .get("cookie_warning")
        .is_none());

    // Unallowlisted localhost:<same-port> on 127.0.0.1:<port> stays 403 with actionable hint.
    let unallowed = format!("http://localhost:{}", daemon.http_addr().port());
    let (st_403, _, body_403) = req_http(
        &daemon,
        "GET /api/v2/health",
        &format!("Origin: {unallowed}\r\nX-Fes2-Token: {tok}\r\n"),
        None,
    )?;
    assert_eq!(st_403, 403);
    assert!(body_403.contains(&format!("expected '{bound_orig}'")));
    assert!(body_403.contains("--allow-origin") && body_403.contains("SameSite=Strict"));
    daemon.shutdown();
    Ok(())
}

fn assert_asset_err(
    daemon: &DaemonHandle,
    (mp, hdr, body): (&str, &str, Option<&str>),
    (status, code, retryable): (u16, ErrorCode, bool),
) -> TestResult {
    let (st, _, raw) = req_http(daemon, mp, hdr, body)?;
    assert_eq!(st, status, "case {mp}: {raw}");
    let env = RpcEnvelope::from_json_str(&raw)?;
    assert!(!env.ok);
    let ferr = env.error.ok_or("missing canonical FesError")?;
    assert_eq!(ferr.code, code, "case {mp}");
    assert_eq!(ferr.retryable, retryable, "case {mp}");
    assert!(!ferr.message.is_empty());
    Ok(())
}

#[test]
fn assets_errors_unify_onto_canonical_fes_error_envelope() -> TestResult {
    let tmp = TempDir::new()?;
    seed_three_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(
        tmp.path(),
        Some(Arc::new(PublicReaderAuthorizer)),
    ))?;
    let admin = daemon.issue_token("admin")?;
    let reader = daemon.issue_token("reader-agent")?;
    let ah = format!("Authorization: Bearer {admin}\r\n");
    let rh = format!("Authorization: Bearer {reader}\r\n");

    assert_eq!(
        req_http(
            &daemon,
            "POST /api/v2/assets/public/assets/logo.txt",
            &ah,
            Some("v1"),
        )?
        .0,
        201
    );

    let big_hdr = format!("{ah}Content-Length: 5000000\r\n");
    assert_asset_err(
        &daemon,
        ("GET /api/v2/assets/public/../escape.txt", &ah, None),
        (400, ErrorCode::InvalidArgument, false),
    )?;
    assert_asset_err(
        &daemon,
        (
            "POST /api/v2/assets/public/notes/bypass.md",
            &ah,
            Some("# bad"),
        ),
        (400, ErrorCode::InvalidArgument, false),
    )?;
    assert_asset_err(
        &daemon,
        ("GET /api/v2/assets/secret/assets/x.txt", &rh, None),
        (403, ErrorCode::PermissionDenied, false),
    )?;
    assert_asset_err(
        &daemon,
        ("POST /api/v2/assets/docs-ro/assets/x.txt", &ah, Some("ro")),
        (403, ErrorCode::PermissionDenied, false),
    )?;
    assert_asset_err(
        &daemon,
        ("GET /api/v2/assets/public/assets/missing.png", &ah, None),
        (404, ErrorCode::NotFound, false),
    )?;
    assert_asset_err(
        &daemon,
        ("DELETE /api/v2/assets/public/assets/logo.txt", &ah, None),
        (405, ErrorCode::InvalidArgument, false),
    )?;
    assert_asset_err(
        &daemon,
        (
            "POST /api/v2/assets/public/assets/logo.txt?overwrite=%ZZ",
            &ah,
            None,
        ),
        (400, ErrorCode::InvalidArgument, false),
    )?;
    assert_asset_err(
        &daemon,
        ("POST /api/v2/assets/public/assets/huge.bin", &big_hdr, None),
        (413, ErrorCode::InvalidArgument, false),
    )?;
    assert_asset_err(
        &daemon,
        (
            "POST /api/v2/assets/public/assets/logo.txt?overwrite=false",
            &ah,
            Some("v2"),
        ),
        (409, ErrorCode::Conflict, true),
    )?;
    daemon.shutdown();
    Ok(())
}

#[test]
fn http_query_percent_decoding_and_encoded_token_rejection() -> TestResult {
    let tmp = TempDir::new()?;
    seed_three_kbs(tmp.path())?;
    let orig = "http://localhost:5173";
    let daemon = start_daemon_with_origins(daemon_cfg(tmp.path(), None), &[orig.into()])?;
    let tok = daemon.token().to_owned();
    let ah = format!("Origin: {orig}\r\nAuthorization: Bearer {tok}\r\n");

    // Percent-encoded overwrite=fa%6Cse decodes to "false" -> 409 Conflict; '+' stays literal '+'.
    assert_eq!(
        req_http(
            &daemon,
            "POST /api/v2/assets/public/assets/q.txt",
            &ah,
            Some("1")
        )?
        .0,
        201
    );
    assert_eq!(
        req_http(
            &daemon,
            "POST /api/v2/assets/public/assets/q.txt?%6Fverwrite=fa%6Cse&tag=a+b",
            &ah,
            Some("2")
        )?
        .0,
        409
    );

    // Percent-encoded ?%74%6F%6B%65%6E=... ('token') and bare ?token on POST /auth/session fail 400.
    for target in [
        format!("POST /auth/session?%74%6F%6B%65%6E={tok}"),
        "POST /auth/session?token".to_owned(),
    ] {
        let (st, hdrs, _) = req_http(&daemon, &target, &ah, Some(""))?;
        assert_eq!(st, 400, "target={target}");
        assert!(!hdrs.contains("Set-Cookie:"));
    }

    // Malformed percent-escapes and %00 return 400 with CORS headers, while forged Origin stays 403.
    for bad_q in ["?kb=%ZZ", "?kb=%2", "?kb=pub%00lic", "?kb=%FF"] {
        let (st, hdrs, _) = req_http(&daemon, &format!("GET /api/v2/events{bad_q}"), &ah, None)?;
        assert_eq!(st, 400, "bad_q={bad_q}");
        assert!(hdrs.contains(&format!("Access-Control-Allow-Origin: {orig}\r\n")));
    }
    let (st_evil, hdrs_evil, _) = req_http(
        &daemon,
        "GET /api/v2/events?kb=%ZZ",
        "Origin: https://evil.example\r\n",
        None,
    )?;
    assert_eq!(st_evil, 403);
    assert!(!hdrs_evil.contains("Access-Control-Allow-Origin"));
    daemon.shutdown();
    Ok(())
}

#[test]
fn discovery_exposes_library_and_read_scope_filtered_mounted_kbs() -> TestResult {
    let tmp = TempDir::new()?;
    seed_three_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(
        tmp.path(),
        Some(Arc::new(PublicReaderAuthorizer)),
    ))?;
    let admin = daemon.issue_token("admin")?;
    let reader = daemon.issue_token("reader-agent")?;

    let (st_a, _, body_a) = req_http(
        &daemon,
        "GET /api/v2",
        &format!("Authorization: Bearer {admin}\r\n"),
        None,
    )?;
    assert_eq!(st_a, 200);
    let disc_a: Value = serde_json::from_str(&body_a)?;
    assert_eq!(disc_a["library"], "wave-c-ui");
    assert_eq!(disc_a["inspector_endpoint"], "/");
    assert_eq!(disc_a["features"]["inspector"], true);
    let admin_kbs: Vec<&str> = disc_a["kbs"]
        .as_array()
        .expect("kbs")
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert_eq!(admin_kbs, vec!["docs-ro", "public", "secret"]);
    let docs_ro = disc_a["kbs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["kb"] == "docs-ro")
        .unwrap();
    assert_eq!(docs_ro["read_only"], true);

    let (st_r, _, body_r) = req_http(
        &daemon,
        "GET /api/v2",
        &format!("Authorization: Bearer {reader}\r\n"),
        None,
    )?;
    assert_eq!(st_r, 200);
    assert!(
        !body_r.contains("secret"),
        "unauthorized KB leaked in discovery: {body_r}"
    );
    let disc_r: Value = serde_json::from_str(&body_r)?;
    assert_eq!(disc_r["library"], "wave-c-ui");
    let reader_kbs: Vec<&str> = disc_r["kbs"]
        .as_array()
        .expect("kbs")
        .iter()
        .filter_map(|k| k["kb"].as_str())
        .collect();
    assert_eq!(reader_kbs, vec!["docs-ro", "public"]);
    daemon.shutdown();
    Ok(())
}

#[test]
fn embedded_inspector_get_root_csp_session_rpc_and_serve_banners() -> TestResult {
    let tmp = TempDir::new()?;
    seed_three_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(
        tmp.path(),
        Some(Arc::new(PublicReaderAuthorizer)),
    ))?;
    let reader = daemon.issue_token("reader-agent")?;

    assert_eq!(
        req_http_host(&daemon, "GET /", "evil.example:8787", "", None)?.0,
        403
    );
    let (st_405, h_405, _) = req_http(&daemon, "POST /", "", Some(""))?;
    assert_eq!(st_405, 405);
    assert!(h_405.contains("Allow: GET\r\n"));
    assert_eq!(
        req_http(&daemon, "GET /", "Authorization: Bearer bad\r\n", None)?.0,
        401
    );

    let (st1, h1, html1) = req_http(&daemon, "GET /", "", None)?;
    let (st2, h2, _) = req_http(&daemon, "GET /", "", None)?;
    assert_eq!((st1, st2), (200, 200));
    assert!(h1.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(h1.contains("X-Content-Type-Options: nosniff\r\n"));
    assert!(h1.contains("X-Frame-Options: DENY\r\n"));
    assert!(h1.contains("Referrer-Policy: no-referrer\r\n"));
    let csp1 = h1
        .lines()
        .find_map(|l| l.strip_prefix("Content-Security-Policy: "))
        .expect("CSP");
    let csp2 = h2
        .lines()
        .find_map(|l| l.strip_prefix("Content-Security-Policy: "))
        .expect("CSP");
    assert_ne!(csp1, csp2, "CSP nonce must rotate per request");
    assert!(csp1.contains("default-src 'self'") && !csp1.contains("unsafe-inline"));
    assert!(!html1.contains("https://") && !html1.contains("innerHTML"));
    assert!(!html1.contains("secret") && !html1.contains("wave-c-ui") && !html1.contains(&reader));

    // Exercise the inspector's cookie-authenticated read-only workflow end to end.
    let login_body = json!({ "token": reader }).to_string();
    let (st_l, h_l, _) = req_http(
        &daemon,
        "POST /auth/session",
        "Content-Type: application/json\r\n",
        Some(&login_body),
    )?;
    assert_eq!(st_l, 200);
    let cookie = h_l
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .expect("cookie");
    let ch = format!("Cookie: {cookie}\r\nContent-Type: application/json\r\n");
    let q_req = serde_json::to_string(&Request::Query(QueryRequest::default()))?;
    let (_, _, q_body) = req_http(&daemon, "POST /api/v2/rpc", &ch, Some(&q_req))?;
    assert!(!q_body.contains("sec-seed") && q_body.contains("task-ui-1"));
    let g_req = serde_json::to_string(&Request::Get(GetRequest {
        kb: Some("public".into()),
        id: "task-ui-1".into(),
        ..Default::default()
    }))?;
    let (_, _, g_body) = req_http(&daemon, "POST /api/v2/rpc", &ch, Some(&g_req))?;
    assert_eq!(serde_json::from_str::<Value>(&g_body)?["ok"], true);
    daemon.shutdown();
    assert_cli_serve_banners(tmp.path())
}

fn assert_cli_serve_banners(root: &Path) -> TestResult {
    let help = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .args(["serve", "--help"])
        .env("FES2_CACHE_DIR", root.join("cache"))
        .output()?;
    assert!(help.status.success());
    let help_txt = String::from_utf8_lossy(&help.stdout);
    assert!(help_txt.contains("--open") && help_txt.contains("GET  /"));

    let tok_file = root.join("cli-serve.token");
    let root_s = root.to_str().ok_or("non-utf8 root")?;
    let tok_s = tok_file.to_str().ok_or("non-utf8 tok_file")?;
    let mut txt_child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .args([
            "-C",
            root_s,
            "--format",
            "text",
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--token-file",
            tok_s,
            "--allow-origin",
            "http://localhost:5173",
        ])
        .env("FES2_CACHE_DIR", root.join("cache"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut banner_lines = Vec::new();
    {
        let stdout = txt_child.stdout.take().ok_or("missing stdout")?;
        let mut rdr = BufReader::new(stdout);
        for _ in 0..8 {
            let mut l = String::new();
            if rdr.read_line(&mut l)? == 0 {
                break;
            }
            banner_lines.push(l);
        }
    }
    let _guard = ChildKillGuard(txt_child);
    let banner = banner_lines.join("");
    let raw_tok = std::fs::read_to_string(&tok_file)?.trim().to_owned();
    assert!(banner.contains("FeS2 daemon ready") && banner.contains("inspector:"));
    assert!(banner.contains("wave-c-ui") && banner.contains("cookie note:"));
    assert!(
        !banner.contains(&raw_tok),
        "TTY banner must never print raw secret token"
    );

    let mut j_child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .args([
            "-C",
            root_s,
            "--jsonl",
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--token-file",
            tok_s,
        ])
        .env("FES2_CACHE_DIR", root.join("cache"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut j_line = String::new();
    if let Some(out) = j_child.stdout.take() {
        BufReader::new(out).read_line(&mut j_line)?;
    }
    let _j_guard = ChildKillGuard(j_child);
    let j_val: Value = serde_json::from_str(j_line.trim())?;
    assert_eq!(
        (j_val["ok"].as_bool(), j_val["library"].as_str()),
        (Some(true), Some("wave-c-ui"))
    );
    assert!(j_val["inspector_url"]
        .as_str()
        .is_some_and(|u| u.ends_with('/')));
    assert!(!j_line.contains(&raw_tok));
    Ok(())
}
