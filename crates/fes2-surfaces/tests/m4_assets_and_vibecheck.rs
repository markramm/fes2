#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::isolated_command;
use fes2_engine::sha256::sha256_bytes_hex;
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, InitRequest, InitTemplate, LintRequest, OrientRequest, Outcome,
    Principal, Request,
};
use fes2_surfaces::daemon::{start_daemon_with_origins, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

struct AssetTestAuthorizer;

impl Authorizer for AssetTestAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader-agent" => {
                matches!(kb, "public" | "mount-ro" | "schema-ro") && matches!(cap, Capability::Read)
            }
            _ => false,
        }
    }
}

fn req_http_bytes(
    daemon: &DaemonHandle,
    method_path: &str,
    extra_hdrs: &str,
    body: Option<&[u8]>,
) -> Result<(u16, String, Vec<u8>), String> {
    let host = daemon.http_addr();
    let head = match body {
        Some(b) => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n",
            b.len()
        ),
        None => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Connection: close\r\n\r\n"
        ),
    };
    let mut s = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(b) = body {
        s.write_all(b).map_err(|e| e.to_string())?;
    }
    s.flush().map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(|e| e.to_string())?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "missing HTTP header terminator".to_owned())?;
    let hdrs = String::from_utf8_lossy(&raw[..split]).into_owned();
    let resp_body = raw[split + 4..].to_vec();
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status: {hdrs}"))?;
    Ok((status, hdrs, resp_body))
}

fn open_sse(
    daemon: &DaemonHandle,
    tok: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
    let host = daemon.http_addr();
    let raw = format!(
        "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n\r\n"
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
    r.get_ref()
        .set_read_timeout(Some(Duration::from_millis(120)))?;
    Ok((s, r))
}

fn read_sse_event(r: &mut BufReader<UnixStream>, expected: &str) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut cur_event: Option<String> = None;
    while Instant::now() < deadline {
        let mut line = String::new();
        match r.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let t = line.trim_end_matches(['\r', '\n']);
                if let Some(ev) = t.strip_prefix("event: ") {
                    cur_event = Some(ev.to_owned());
                } else if let Some(data) = t.strip_prefix("data: ") {
                    if cur_event.as_deref() == Some(expected) {
                        return serde_json::from_str(data).ok();
                    }
                    cur_event = None;
                }
            }
            Err(_) => continue,
        }
    }
    None
}

fn seed_asset_library(root: &Path) -> TestResult {
    let eng = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret", "mount-ro", "schema-ro"] {
        eng.execute(Request::Init(InitRequest {
            dir: root.join(name),
            name: Some(name.into()),
            template: InitTemplate::Notes,
        }))?;
    }
    let schema_ro_yaml = root.join("schema-ro/kb.yaml");
    let raw = std::fs::read_to_string(&schema_ro_yaml)?;
    std::fs::write(&schema_ro_yaml, format!("read_only: true\n{raw}"))?;
    for (rel, bytes) in [
        ("mount-ro/assets/ro.txt", &b"mount-readonly"[..]),
        ("schema-ro/assets/ro.txt", &b"schema-readonly"[..]),
        ("secret/assets/private.txt", &b"top-secret"[..]),
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, bytes)?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"assets-lib\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\nmount-ro = { path = \"mount-ro\", read_only = true }\nschema-ro = \"schema-ro\"\n",
    )?;
    Ok(())
}

fn start_assets_daemon(root: &Path, origin: &str) -> Result<DaemonHandle, Box<dyn Error>> {
    let cfg = DaemonConfig {
        cwd: root.to_path_buf(),
        cache_dir: Some(root.join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(root.join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(AssetTestAuthorizer)),
    };
    Ok(start_daemon_with_origins(cfg, &[origin.to_owned()])?)
}

fn assert_cors(hdrs: &str, origin: &str) {
    assert!(hdrs.contains(&format!("Access-Control-Allow-Origin: {origin}\r\n")));
    assert!(hdrs.contains("Access-Control-Allow-Credentials: true\r\n"));
    assert!(hdrs.contains("Vary: Origin\r\n"));
}

fn verify_asset_case(
    daemon: &DaemonHandle,
    sse_reader: &mut BufReader<UnixStream>,
    origin: &str,
    auth: &str,
    case: (&str, &[u8], &str, bool, bool),
) -> TestResult {
    let (rel, data, expected_ct, expect_sandbox, expect_attach) = case;
    let post_hdrs = format!("{auth}Content-Type: {expected_ct}\r\n");
    let (st_p, h_p, b_p) = req_http_bytes(
        daemon,
        &format!("POST /api/v2/assets/public/{rel}"),
        &post_hdrs,
        Some(data),
    )?;
    assert_eq!(st_p, 201, "POST {rel}: {}", String::from_utf8_lossy(&b_p));
    assert_cors(&h_p, origin);
    let expected_sha = format!("sha256:{}", sha256_bytes_hex(data));
    assert_eq!(
        serde_json::from_slice::<Value>(&b_p)?,
        json!({ "ok": true, "kb": "public", "path": rel, "bytes": data.len(), "sha256": expected_sha })
    );
    let sse = read_sse_event(sse_reader, "asset.uploaded").expect("asset.uploaded SSE");
    assert_eq!(
        (sse["kb"].as_str(), sse["actor"].as_str()),
        (Some("public"), Some("admin"))
    );
    assert_eq!(
        (sse["path"].as_str(), sse["sha256"].as_str()),
        (Some(rel), Some(expected_sha.as_str()))
    );

    let (st_g, h_g, b_g) = req_http_bytes(
        daemon,
        &format!("GET /api/v2/assets/public/{rel}"),
        auth,
        None,
    )?;
    assert_eq!(st_g, 200, "GET {rel}");
    assert_cors(&h_g, origin);
    assert!(h_g.contains(&format!("Content-Type: {expected_ct}\r\n")));
    assert!(h_g.contains("X-Content-Type-Options: nosniff\r\n"));
    assert!(h_g.contains("Cache-Control: no-store\r\n"));
    let has_sandbox_csp =
        h_g.contains("Content-Security-Policy: default-src 'none'") && h_g.contains("sandbox\r\n");
    assert_eq!(has_sandbox_csp, expect_sandbox);
    assert_eq!(
        h_g.contains("Content-Disposition: attachment\r\n"),
        expect_attach
    );
    assert_eq!(b_g, data, "exact bytes mismatch for {rel}");
    Ok(())
}

#[test]
fn assets_upload_fetch_headers_roundtrip_sse_and_discovery() -> TestResult {
    let tmp = TempDir::new()?;
    seed_asset_library(tmp.path())?;
    let origin = "http://localhost:5173";
    let daemon = start_assets_daemon(tmp.path(), origin)?;
    let admin = daemon.issue_token("admin")?;
    let auth = format!("Origin: {origin}\r\nAuthorization: Bearer {admin}\r\n");

    let (st_d, h_d, b_d) = req_http_bytes(&daemon, "GET /api/v2", &auth, None)?;
    assert_eq!(st_d, 200);
    assert_cors(&h_d, origin);
    let disc: Value = serde_json::from_slice(&b_d)?;
    let routes = disc["routes"].as_array().expect("routes");
    for method in ["GET", "POST"] {
        assert!(routes
            .iter()
            .any(|r| r["method"] == method && r["path"] == "/api/v2/assets/:kb/<path>"));
    }

    let (_sse_stream, mut sse_reader) = open_sse(&daemon, &admin)?;
    let png: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff];
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
    let html = b"<!doctype html><html><body>hello</body></html>";
    let pdf = b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n%%EOF\n";
    for case in [
        ("assets/comps/hero.png", png, "image/png", false, false),
        (
            "assets/diagrams/arch.svg",
            svg,
            "image/svg+xml",
            true,
            false,
        ),
        (
            "assets/preview/page.html",
            html,
            "text/html; charset=utf-8",
            true,
            true,
        ),
        ("assets/docs/spec.pdf", pdf, "application/pdf", false, false),
    ] {
        verify_asset_case(&daemon, &mut sse_reader, origin, &auth, case)?;
    }

    let (st_c, _, _) = req_http_bytes(
        &daemon,
        "POST /api/v2/assets/public/assets/comps/hero.png?overwrite=false",
        &auth,
        Some(b"dup"),
    )?;
    assert_eq!(st_c, 409);
    let (st_404, h_404, _) = req_http_bytes(
        &daemon,
        "GET /api/v2/assets/public/assets/missing.png",
        &auth,
        None,
    )?;
    assert_eq!(st_404, 404);
    assert_cors(&h_404, origin);
    let (st_405, h_405, _) = req_http_bytes(
        &daemon,
        "DELETE /api/v2/assets/public/assets/comps/hero.png",
        &auth,
        None,
    )?;
    assert_eq!(st_405, 405);
    assert!(h_405.contains("Allow: GET, POST\r\n"));
    drop((sse_reader, _sse_stream));
    daemon.shutdown();
    Ok(())
}

#[test]
fn assets_enforce_authz_and_read_only_mount_and_schema() -> TestResult {
    let tmp = TempDir::new()?;
    seed_asset_library(tmp.path())?;
    let origin = "http://localhost:5173";
    let daemon = start_assets_daemon(tmp.path(), origin)?;
    let admin_h = format!(
        "Origin: {origin}\r\nAuthorization: Bearer {}\r\n",
        daemon.issue_token("admin")?
    );
    let reader_h = format!(
        "Origin: {origin}\r\nAuthorization: Bearer {}\r\n",
        daemon.issue_token("reader-agent")?
    );

    assert_eq!(
        req_http_bytes(&daemon, "GET /api/v2/assets/public/a.png", "", None)?.0,
        401
    );

    for (req_line, body) in [
        ("GET /api/v2/assets/secret/assets/private.txt", None),
        (
            "POST /api/v2/assets/secret/assets/x.txt",
            Some(&b"nope"[..]),
        ),
        ("GET /api/v2/assets/no-such-kb/assets/x.txt", None),
        (
            "POST /api/v2/assets/public/assets/denied.txt",
            Some(&b"nope"[..]),
        ),
    ] {
        let (st, _, raw) = req_http_bytes(&daemon, req_line, &reader_h, body)?;
        let v: Value = serde_json::from_slice(&raw)?;
        assert_eq!((st, v["ok"].as_bool()), (403, Some(false)));
        assert_eq!(v["error"]["code"], "PERMISSION_DENIED");
    }

    for (kb, expected) in [
        ("mount-ro", &b"mount-readonly"[..]),
        ("schema-ro", &b"schema-readonly"[..]),
    ] {
        let (st_g, _, body_g) = req_http_bytes(
            &daemon,
            &format!("GET /api/v2/assets/{kb}/assets/ro.txt"),
            &admin_h,
            None,
        )?;
        assert_eq!((st_g, body_g.as_slice()), (200, expected));
        let (st_p, _, raw_p) = req_http_bytes(
            &daemon,
            &format!("POST /api/v2/assets/{kb}/assets/new.txt"),
            &admin_h,
            Some(b"blocked"),
        )?;
        let v: Value = serde_json::from_slice(&raw_p)?;
        assert_eq!((st_p, v["ok"].as_bool()), (403, Some(false)));
        assert_eq!(v["error"]["code"], "PERMISSION_DENIED");
        assert!(v.to_string().contains("read_only"));
        assert!(!tmp.path().join(kb).join("assets/new.txt").exists());
    }

    assert_eq!(
        req_http_bytes(
            &daemon,
            "GET /api/v2/assets/ghost-kb/assets/x.png",
            &admin_h,
            None
        )?
        .0,
        403
    );
    daemon.shutdown();
    Ok(())
}

#[test]
fn assets_reject_path_traversal_internal_files_and_symlinks() -> TestResult {
    let tmp = TempDir::new()?;
    seed_asset_library(tmp.path())?;
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside)?;
    let secret_file = outside.join("secret.txt");
    std::fs::write(&secret_file, b"outside-secret")?;

    let public_root = tmp.path().join("public");
    std::fs::create_dir_all(public_root.join("assets"))?;
    std::fs::create_dir_all(public_root.join(".git"))?;
    std::fs::write(public_root.join(".git/HEAD"), b"ref: refs/heads/main\n")?;
    symlink(&secret_file, public_root.join("assets/linked.txt"))?;
    symlink(&outside, public_root.join("assets/linked-dir"))?;

    let daemon = start_assets_daemon(tmp.path(), "http://localhost:5173")?;
    let admin = daemon.issue_token("admin")?;
    let auth = format!("Authorization: Bearer {admin}\r\n");

    let bad_paths = [
        "/api/v2/assets/public/../outside/secret.txt",
        "/api/v2/assets/public/%2e%2e/outside/secret.txt",
        "/api/v2/assets/public/assets/..%2f..%2foutside/secret.txt",
        "/api/v2/assets/public/.kb/meta/x.jsonl",
        "/api/v2/assets/public/.git/HEAD",
        "/api/v2/assets/public/kb.yaml",
        "/api/v2/assets/public//assets/foo.png",
        "/api/v2/assets/public/assets/a%5cb.png",
        "/api/v2/assets/public/assets/a%00b.png",
        "/api/v2/assets/public/assets/linked.txt",
        "/api/v2/assets/public/assets/linked-dir/secret.txt",
        "/api/v2/assets/public/assets/CON.png",
        "/api/v2/assets/public/assets/ads.png:stream",
        "/api/v2/assets/public/.gitignore",
    ];

    for p in bad_paths {
        let (st_g, _, _) = req_http_bytes(&daemon, &format!("GET {p}"), &auth, None)?;
        assert_eq!(st_g, 400, "GET {p} must be rejected with 400");

        let (st_p, _, _) = req_http_bytes(&daemon, &format!("POST {p}"), &auth, Some(b"pwned"))?;
        assert_eq!(st_p, 400, "POST {p} must be rejected with 400");
    }
    // Markdown entries must never be overwritten via POST /api/v2/assets (must use RPC create/patch).
    let (st_md, _, _) = req_http_bytes(
        &daemon,
        "POST /api/v2/assets/public/notes/p-seed.md",
        &auth,
        Some(b"# Bypassed"),
    )?;
    assert_eq!(st_md, 400, "POST .md via assets must be rejected with 400");

    // Outside file and symlinked dir remain completely untouched.
    assert_eq!(std::fs::read(&secret_file)?, b"outside-secret");
    assert!(!outside.join("new.txt").exists());
    let (st_new_in_link, _, _) = req_http_bytes(
        &daemon,
        "POST /api/v2/assets/public/assets/linked-dir/new.txt",
        &auth,
        Some(b"escape"),
    )?;
    assert_eq!(st_new_in_link, 400);
    assert!(!outside.join("new.txt").exists());

    daemon.shutdown();
    Ok(())
}

fn create_entry(
    eng: &Engine,
    entry_type: &str,
    id: Option<&str>,
    title: &str,
    fields_val: Value,
    body: &str,
) -> Result<String, Box<dyn Error>> {
    let fields: BTreeMap<String, Value> = serde_json::from_value(fields_val)?;
    let Outcome::Write(w) = eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: entry_type.into(),
        id: id.map(str::to_owned),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.into(),
        dry_run: false,
    }))?
    else {
        return Err("expected Write outcome".into());
    };
    Ok(w.id)
}

fn seed_vibecheck_entries(eng: &Engine) -> TestResult {
    let adr_id = create_entry(
        eng,
        "adr",
        None,
        "Use Local Loopback Asset Routes",
        json!({ "status": "accepted" }),
        "Serve KB-local comps over loopback HTTP.",
    )?;
    assert_eq!(adr_id, "adr-0001");
    for (ty, id, title, fields, body) in [
        (
            "framework_note",
            "svelte-images",
            "Svelte Asset Image Reloading",
            json!({ "framework": "svelte", "version": "5", "informs": ["canvas-design"] }),
            "Append cache-busting sha256 query param on asset.uploaded.",
        ),
        (
            "design",
            "canvas-design",
            "Visual Canvas Spec",
            json!({ "status": "accepted", "tracks": ["adr-0001"] }),
            "Canvas renders pinned design comps inline.",
        ),
        (
            "comp",
            "home-comp",
            "Home Screen v1 Comp",
            json!({ "status": "approved", "surface": "web", "asset_path": "assets/home-v1.png", "illustrates": ["canvas-design"] }),
            "![Home Comp](../assets/home-v1.png)\n",
        ),
        (
            "milestone",
            "m1-launch",
            "M1 Studio Launch",
            json!({ "status": "active", "target_date": "2026-06-01", "tracks": ["canvas-design", "adr-0001"] }),
            "Ship first visual planning milestone.",
        ),
        (
            "backlog_item",
            "build-canvas",
            "Implement Canvas Comp Viewer",
            json!({ "status": "accepted", "priority": "high", "milestone": "m1-launch", "implements": ["canvas-design", "home-comp"], "tracks": ["adr-0001"] }),
            "Build the interactive comp viewer.",
        ),
    ] {
        create_entry(eng, ty, Some(id), title, fields, body)?;
    }
    Ok(())
}

#[test]
fn vibecheck_template_init_entries_orient_profiles_and_lint_clean() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("studio");
    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args([
            "init",
            kb_dir.to_str().unwrap(),
            "--template",
            "vibecheck",
            "--name",
            "studio",
        ])
        .env("FES2_CACHE_DIR", tmp.path().join("cache"))
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::null())
        .output()?;
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::create_dir_all(kb_dir.join("assets"))?;
    std::fs::write(kb_dir.join("assets/home-v1.png"), b"\x89PNG\r\n\x1a\n")?;
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));
    seed_vibecheck_entries(&eng)?;
    let has = |secs: &BTreeMap<String, Vec<fes2_model::EntryHit>>, sec: &str, id: &str| {
        secs.get(sec)
            .is_some_and(|hits| hits.iter().any(|h| h.id == id))
    };

    let Outcome::Orient(builder) = eng.execute(Request::Orient(OrientRequest {
        profile: Some("builder".into()),
        id: Some("build-canvas".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Orient outcome for builder".into());
    };
    assert_eq!(builder.profile.as_deref(), Some("builder"));
    assert_eq!(
        builder.focal_entry.as_ref().map(|e| e.id.as_str()),
        Some("build-canvas")
    );
    assert!(has(&builder.sections, "designs_and_comps", "canvas-design"));
    assert!(has(&builder.sections, "designs_and_comps", "home-comp"));
    assert!(has(&builder.sections, "framework_notes", "svelte-images"));
    assert!(has(&builder.sections, "governing_adrs", "adr-0001"));

    let Outcome::Orient(arch) = eng.execute(Request::Orient(OrientRequest {
        profile: Some("architect".into()),
        id: Some("canvas-design".into()),
        ..Default::default()
    }))?
    else {
        return Err("expected Orient outcome for architect".into());
    };
    assert_eq!(arch.profile.as_deref(), Some("architect"));
    assert!(has(&arch.sections, "adrs", "adr-0001"));
    assert!(has(&arch.sections, "designs_and_comps", "home-comp"));
    assert!(has(&arch.sections, "framework_notes", "svelte-images"));

    let Outcome::Lint(lint) = eng.execute(Request::Lint(LintRequest::default()))? else {
        return Err("expected Lint outcome".into());
    };
    assert_eq!(lint.error_count, 0, "lint errors: {:?}", lint.findings);
    assert_eq!(lint.warning_count, 0, "lint warnings: {:?}", lint.findings);
    Ok(())
}
