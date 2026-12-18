#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, InitRequest, InitTemplate, Principal, QueuePullNextRequest,
    QueueReleaseRequest, Request,
};
use fes2_surfaces::daemon::{start_daemon, start_daemon_with_origins, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;
type SseFrameList = Vec<(String, Value)>;

struct PublicReaderAuthorizer;

impl Authorizer for PublicReaderAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => kb == "public" && matches!(cap, Capability::Read),
            _ => false,
        }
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

fn open_sse(
    daemon: &DaemonHandle,
    tok: &str,
    extra: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
    let host = daemon.http_addr();
    let raw = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n{extra}\r\n"
    );
    let mut s = daemon.open_http_pair_stream()?;
    s.write_all(raw.as_bytes())?;
    s.flush()?;
    let mut r = BufReader::new(s.try_clone()?);
    let mut hdrs = String::new();
    loop {
        let mut line = String::new();
        r.read_line(&mut line)?;
        hdrs.push_str(&line);
        if hdrs.ends_with(": connected\n\n") || line.is_empty() {
            break;
        }
    }
    assert!(
        hdrs.starts_with("HTTP/1.1 200 OK"),
        "SSE connect failed: {hdrs}"
    );
    r.get_ref()
        .set_read_timeout(Some(Duration::from_millis(150)))?;
    Ok((s, r))
}

fn read_sse_until(
    reader: &mut BufReader<UnixStream>,
    timeout: Duration,
    mut stop: impl FnMut(&[(String, Value)]) -> bool,
) -> Vec<(String, Value)> {
    let deadline = Instant::now() + timeout;
    let mut events = Vec::new();
    let mut cur_event: Option<String> = None;
    while Instant::now() < deadline && !stop(&events) {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let t = line.trim_end_matches(['\r', '\n']);
                if let Some(name) = t.strip_prefix("event: ") {
                    cur_event = Some(name.to_owned());
                } else if let Some(data) = t.strip_prefix("data: ") {
                    if let Some(name) = cur_event.take() {
                        events.push((name, serde_json::from_str(data).unwrap_or(Value::Null)));
                    }
                }
            }
            Err(_) => continue,
        }
    }
    events
}

fn seed_two_kbs(root: &Path) -> TestResult {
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
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"review-edges\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    let mut fields = BTreeMap::new();
    fields.insert("kind".into(), json!("feature"));
    fields.insert("status".into(), json!("done"));
    eng.execute(Request::Create(CreateRequest {
        kb: Some("public".into()),
        entry_type: "backlog_item".into(),
        id: Some("done-1".into()),
        title: "Settled Item".into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: "Settled.".into(),
        dry_run: false,
    }))?;
    Ok(())
}

#[test]
fn localhost_bind_auto_allows_origin_display_url_webview_guidance_and_dup_query_reject(
) -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let cfg = DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "localhost:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    };
    let daemon = start_daemon_with_origins(cfg, &["tauri://localhost".into()])?;
    let port = daemon.http_addr().port();
    let lh_orig = format!("http://localhost:{port}");
    let ip_orig = format!("http://{}", daemon.http_addr());
    let tok = daemon.token().to_owned();
    assert_eq!(daemon.display_url(), lh_orig);

    // Auto-allowed http://localhost:<port> AND bound http://<ip>:<port> both succeed; other port 403s.
    for ok_orig in [lh_orig.as_str(), ip_orig.as_str()] {
        let (st, hdrs, _) = req_http_host(
            &daemon,
            "GET /api/v2/whoami",
            &format!("localhost:{port}"),
            &format!("Origin: {ok_orig}\r\nAuthorization: Bearer {tok}\r\n"),
            None,
        )?;
        assert_eq!(st, 200, "origin {ok_orig} must be accepted");
        assert!(hdrs.contains(&format!("Access-Control-Allow-Origin: {ok_orig}\r\n")));
        assert!(hdrs.contains("Access-Control-Expose-Headers: X-Fes2-Api-Version, Retry-After\r\n"));
    }
    let bad_port = if port == 65535 { 65534 } else { port + 1 };
    assert_eq!(
        req_http_host(
            &daemon,
            "GET /api/v2/whoami",
            &format!("localhost:{port}"),
            &format!("Origin: http://localhost:{bad_port}\r\nAuthorization: Bearer {tok}\r\n"),
            None,
        )?
        .0,
        403
    );

    // GET / with valid Bearer token still returns pure static shell (no library/KB names); HEAD / -> 405.
    let (st_root, h_root, html) = req_http_host(
        &daemon,
        "GET /",
        &format!("localhost:{port}"),
        &format!("Authorization: Bearer {tok}\r\n"),
        None,
    )?;
    assert_eq!(st_root, 200);
    assert!(html.contains(&format!("data-bound-origin=\"{lh_orig}\"")));
    assert!(h_root.contains("Cross-Origin-Opener-Policy: same-origin\r\n"));
    assert!(h_root.contains("Cross-Origin-Resource-Policy: same-origin\r\n"));
    assert!(!html.contains("review-edges") && !html.contains("secret") && !html.contains("style="));
    let (st_head, h_head, _) = req_http(&daemon, "HEAD /", "", None)?;
    assert_eq!(st_head, 405);
    assert!(h_head.contains("Allow: GET\r\n"));

    // Webview Origin tauri://localhost session exchange advises X-Fes2-Token (never --bind tauri).
    let (_, _, sess_b) = req_http(
        &daemon,
        "POST /auth/session",
        &format!("Origin: tauri://localhost\r\nX-Fes2-Token: {tok}\r\n"),
        Some(""),
    )?;
    let warn = serde_json::from_str::<Value>(&sess_b)?["cookie_warning"]
        .as_str()
        .ok_or("missing webview cookie_warning")?
        .to_owned();
    assert!(warn.contains("X-Fes2-Token") && !warn.contains("--bind"));

    // Duplicate query parameter keys are rejected with 400.
    let ah = format!("Authorization: Bearer {tok}\r\n");
    for dup in [
        "GET /api/v2/events?kb=public&kb=secret",
        "GET /api/v2/events?since_seq=1&since_seq=2",
        "POST /auth/session?token=a&token=b",
    ] {
        assert_eq!(req_http(&daemon, dup, &ah, None)?.0, 400, "dup={dup}");
    }
    daemon.shutdown();
    Ok(())
}

#[test]
fn unauth_discovery_and_symlinked_kb_asset_errors_never_leak_host_paths_or_kbs() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let canon_tmp = std::fs::canonicalize(tmp.path())?;
    let raw_tmp_s = tmp.path().display().to_string();
    let canon_tmp_s = canon_tmp.display().to_string();

    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;
    let admin = daemon.issue_token("admin")?;
    let ah = format!("Authorization: Bearer {admin}\r\n");

    // Unauthenticated GET /api/v2 returns 401 and leaks zero library or KB names.
    let (st_unauth, _, body_unauth) = req_http(&daemon, "GET /api/v2", "", None)?;
    assert_eq!(st_unauth, 401);
    for forbidden in ["kbs", "library", "review-edges", "public", "secret"] {
        assert!(
            !body_unauth.contains(forbidden),
            "unauth /api/v2 leaked '{forbidden}': {body_unauth}"
        );
    }

    // Replace `public/.kb` with a symlink to an outside directory; POST /api/v2/assets must 403
    // with OUTSIDE_KB_ROOT and NEVER embed host filesystem paths in the HTTP JSON body.
    let outside = tmp.path().join("outside-dir");
    std::fs::create_dir_all(&outside)?;
    let kb_internal = tmp.path().join("public/.kb");
    if kb_internal.exists() {
        std::fs::remove_dir_all(&kb_internal)?;
    }
    symlink(&outside, &kb_internal)?;

    let (st_sym, _, body_sym) = req_http(
        &daemon,
        "POST /api/v2/assets/public/assets/escape.txt",
        &ah,
        Some("blocked"),
    )?;
    assert_eq!(st_sym, 403, "body={body_sym}");
    let env: Value = serde_json::from_str(&body_sym)?;
    assert_eq!(env["ok"], false);
    assert_eq!(env["error"]["code"], "OUTSIDE_KB_ROOT");
    assert!(
        !body_sym.contains(&raw_tmp_s) && !body_sym.contains(&canon_tmp_s),
        "asset error leaked host path: {body_sym}"
    );
    daemon.shutdown();
    Ok(())
}

fn await_synced_path(
    reader: &mut BufReader<UnixStream>,
    rel_path: &str,
) -> Result<(SseFrameList, Value), Box<dyn Error>> {
    let evts = read_sse_until(reader, Duration::from_secs(3), |list| {
        list.iter().any(|(n, v)| {
            n == "fs.synced"
                && v["changed_paths"]
                    .as_array()
                    .is_some_and(|p| p.contains(&json!(rel_path)))
        })
    });
    let frame = evts
        .iter()
        .find(|(n, v)| {
            n == "fs.synced"
                && v["changed_paths"]
                    .as_array()
                    .is_some_and(|p| p.contains(&json!(rel_path)))
        })
        .map(|(_, v)| v.clone())
        .ok_or_else(|| format!("missing fs.synced for {rel_path}"))?;
    Ok((evts, frame))
}

#[test]
fn fs_synced_covers_force_full_duplicate_id_meta_only_and_multi_kb_batches() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let eng = Engine::new(tmp.path()).with_cache_dir(tmp.path().join("cache"));
    let meta_req: Request = serde_json::from_value(json!({
        "op": "meta_append",
        "params": { "kb": "public", "id": "done-1", "kind": "work_log", "note": "initial note" }
    }))?;
    eng.execute(meta_req)?;

    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;
    let reader = daemon.issue_token("reader-agent")?;
    let (_rs, mut r_sse) = open_sse(&daemon, &reader, "")?;

    // 1. Multi-file + multi-KB batch: two files sharing `dup-shared` in `public` + secret edit.
    std::fs::create_dir_all(tmp.path().join("secret/notes"))?;
    std::fs::write(
        tmp.path().join("secret/notes/sec-batch.md"),
        "---\nid: sec-batch\ntitle: Secret Batch\ntype: note\n---\nTop secret.\n",
    )?;
    let dup_a = tmp.path().join("public/dup-a.md");
    let dup_b = tmp.path().join("public/dup-b.md");
    let dup_doc =
        "---\nid: dup-shared\ntitle: Shared Dup\ntype: component\nkind: module\n---\nDup.\n";
    std::fs::write(&dup_a, dup_doc)?;
    std::fs::write(&dup_b, dup_doc)?;
    let (ev_dup_add, add_f) = await_synced_path(&mut r_sse, "dup-b.md")?;
    assert!(add_f["changed_ids"]
        .as_array()
        .is_some_and(|a| a.contains(&json!("dup-shared"))));

    // 2. Delete one duplicate file: surviving `dup-b.md` keeps `dup-shared` in `changed_ids`, NOT `removed_ids`.
    std::fs::remove_file(&dup_a)?;
    let (ev_dup_del, dup_frame) = await_synced_path(&mut r_sse, "dup-a.md")?;
    assert_eq!(dup_frame["changed_ids"], json!(["dup-shared"]));
    assert_eq!(dup_frame["removed_ids"], json!([]));

    // 3. Meta-only external edit on `.kb/meta/done-1.jsonl` marks `done-1` in `changed_ids`.
    let meta_file = tmp.path().join("public/.kb/meta/done-1.jsonl");
    let existing_meta = std::fs::read_to_string(&meta_file)?;
    std::fs::write(&meta_file, format!("{existing_meta}\n"))?;
    let (ev_meta, meta_frame) = await_synced_path(&mut r_sse, ".kb/meta/done-1.jsonl")?;
    assert_eq!(meta_frame["changed_ids"], json!(["done-1"]));
    assert_eq!(meta_frame["removed_ids"], json!([]));

    // 4. `kb.yaml` edit (`force_full`) adding `ignore_globs: ["dup-b.md"]` removes `dup-shared`.
    let kb_yaml_path = tmp.path().join("public/kb.yaml");
    let orig_yaml = std::fs::read_to_string(&kb_yaml_path)?;
    std::fs::write(
        &kb_yaml_path,
        format!("{orig_yaml}\nignore_globs:\n  - dup-b.md\n"),
    )?;
    let (ev_yaml, yaml_frame) = await_synced_path(&mut r_sse, "kb.yaml")?;
    assert_eq!(yaml_frame["removed_ids"], json!(["dup-shared"]));
    assert_eq!(yaml_frame["changed_ids"], json!(["done-1"]));

    for (_, v) in ev_dup_add
        .iter()
        .chain(ev_dup_del.iter())
        .chain(ev_meta.iter())
        .chain(ev_yaml.iter())
    {
        let s = v.to_string();
        assert!(
            !s.contains("secret") && !s.contains("sec-batch"),
            "leaked: {s}"
        );
    }
    drop((r_sse, _rs));
    daemon.shutdown();
    Ok(())
}

#[test]
fn noop_queue_pull_next_and_noop_release_emit_no_sse_event() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })?;
    let tok = daemon.token().to_owned();
    let (_ss, mut sr) = open_sse(&daemon, &tok, "")?;
    let hdr = format!("Authorization: Bearer {tok}\r\nContent-Type: application/json\r\n");

    // `done-1` is settled (`status: done`), so `queue_pull_next` returns `claimed: false`
    // and `queue_release` on an unclaimed item returns `action: "noop"`.
    let pull_body = serde_json::to_string(&Request::QueuePullNext(QueuePullNextRequest {
        kb: Some("public".into()),
        worker_id: Some("w-idle".into()),
        ..Default::default()
    }))?;
    let (_, _, pull_resp) = req_http(&daemon, "POST /api/v2/rpc", &hdr, Some(&pull_body))?;
    let pull_json: Value = serde_json::from_str(&pull_resp)?;
    assert_eq!(pull_json["result"]["claimed"], false);

    let rel_body = serde_json::to_string(&Request::QueueRelease(QueueReleaseRequest {
        kb: Some("public".into()),
        id: "done-1".into(),
        worker_id: Some("w-idle".into()),
        force: true,
    }))?;
    let _ = req_http(&daemon, "POST /api/v2/rpc", &hdr, Some(&rel_body))?;

    let evts = read_sse_until(&mut sr, Duration::from_millis(350), |_| false);
    assert!(
        evts.is_empty(),
        "noop pull_next / release must not emit SSE events: {evts:?}"
    );
    drop((sr, _ss));
    daemon.shutdown();
    Ok(())
}
