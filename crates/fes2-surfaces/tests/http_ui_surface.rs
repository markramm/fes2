#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, GetRequest, InitRequest, InitTemplate, MoveRequest, PatchOp,
    PatchRequest, Principal, QueryRequest, Request,
};
use fes2_surfaces::daemon::{start_daemon, start_daemon_with_origins, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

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

fn req_http(
    daemon: &DaemonHandle,
    method_path: &str,
    extra_hdrs: &str,
    body: Option<&str>,
) -> Result<(u16, String, String), String> {
    let host = daemon.http_addr();
    let raw = match body {
        Some(b) => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Content-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method_path} HTTP/1.1\r\nHost: {host}\r\n{extra_hdrs}Connection: close\r\n\r\n"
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

fn mk_create(kb: &str, id: &str, title: &str) -> Request {
    Request::Create(CreateRequest {
        kb: Some(kb.into()),
        entry_type: "note".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Body.".into(),
        dry_run: false,
    })
}

fn seed_two_kbs(root: &Path) -> TestResult {
    let eng = Engine::new(root).with_cache_dir(root.join("cache"));
    for name in ["public", "secret"] {
        eng.execute(Request::Init(InitRequest {
            dir: root.join(name),
            name: Some(name.into()),
            template: InitTemplate::Notes,
        }))?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"ui-surface\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    eng.execute(mk_create("public", "p-seed", "Seed Note"))?;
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

fn assert_cors(hdrs: &str, origin: &str) {
    assert!(hdrs.contains(&format!("Access-Control-Allow-Origin: {origin}\r\n")));
    assert!(hdrs.contains("Access-Control-Allow-Credentials: true\r\n"));
    assert!(hdrs.contains("Vary: Origin\r\n"));
}

fn post_rpc(daemon: &DaemonHandle, tok: &str, req: &Request) -> Result<Value, Box<dyn Error>> {
    let body = serde_json::to_string(req)?;
    let hdrs = format!("Authorization: Bearer {tok}\r\nContent-Type: application/json\r\n");
    let (st, _, resp) = req_http(daemon, "POST /api/v2/rpc", &hdrs, Some(&body))?;
    assert_eq!(st, 200);
    Ok(serde_json::from_str(&resp)?)
}

fn create_note(d: &DaemonHandle, tok: &str, kb: &str, id: &str) -> Result<String, Box<dyn Error>> {
    let res = post_rpc(d, tok, &mk_create(kb, id, &format!("Title {id}")))?;
    assert_eq!(res["ok"], true);
    Ok(res["result"]["content_hash"]
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

fn open_sse_raw(
    daemon: &DaemonHandle,
    tok: &str,
    query: &str,
    extra: &str,
) -> Result<(UnixStream, BufReader<UnixStream>, String), Box<dyn Error>> {
    let host = daemon.http_addr();
    let raw = format!(
        "GET /api/v2/events{query} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\n{extra}\r\n"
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
    Ok((s, r, hdrs))
}

struct SseFrame {
    id: Option<u64>,
    event: String,
    data: Value,
}

fn read_sse(
    r: &mut BufReader<UnixStream>,
    timeout: Duration,
    mut stop: impl FnMut(&[SseFrame], usize) -> bool,
) -> (Vec<SseFrame>, usize) {
    let deadline = Instant::now() + timeout;
    let (mut out, mut pings, mut id, mut ev) = (Vec::new(), 0usize, None, None);
    while Instant::now() < deadline && !stop(&out, pings) {
        let mut line = String::new();
        match r.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let t = line.trim_end_matches(['\r', '\n']);
                if t == ": ping" {
                    pings += 1;
                } else if let Some(v) = t.strip_prefix("id: ") {
                    id = v.parse::<u64>().ok();
                } else if let Some(v) = t.strip_prefix("event: ") {
                    ev = Some(v.to_owned());
                } else if let Some(d) = t.strip_prefix("data: ") {
                    if let Some(name) = ev.take() {
                        let data = serde_json::from_str(d).unwrap_or(Value::Null);
                        out.push(SseFrame {
                            id: id.take(),
                            event: name,
                            data,
                        });
                    }
                }
            }
            Err(_) => continue,
        }
    }
    (out, pings)
}

#[test]
fn loopback_cors_preflight_cli_validation_and_error_headers() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let cwd = tmp.path().to_str().unwrap();
    for bad in [
        "*",
        "https://evil.example.com",
        "http://localhost:5173/path",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_fes"))
            .env("FES2_CACHE_DIR", tmp.path().join("cache"))
            .args([
                "-C",
                cwd,
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--allow-origin",
                bad,
            ])
            .stdin(Stdio::null())
            .output()?;
        assert_eq!(out.status.code(), Some(2), "expected exit 2 for {bad}");
    }

    let orig = "http://localhost:5173";
    let daemon = start_daemon_with_origins(
        daemon_cfg(tmp.path(), None),
        &[orig.into(), "http://[::1]:3000".into()],
    )?;
    let tok = daemon.token().to_owned();

    // Forged/non-allowlisted Origin fails 403 with NO ACAO header (including OPTIONS).
    let (st_e, h_e, _) = req_http(
        &daemon,
        "OPTIONS /api/v2/rpc",
        "Origin: https://evil.com\r\n",
        None,
    )?;
    assert_eq!(st_e, 403);
    assert!(!h_e.contains("Access-Control-Allow-Origin"));
    let bad_h = format!("Origin: http://localhost:9999\r\nAuthorization: Bearer {tok}\r\n");
    let (st_p, h_p, _) = req_http(&daemon, "GET /api/v2/health", &bad_h, None)?;
    assert_eq!(st_p, 403);
    assert!(!h_p.contains("Access-Control-Allow-Origin"));

    // Validated OPTIONS preflight runs BEFORE auth with full CORS headers.
    let oh = format!("Origin: {orig}\r\n");
    let (st_o, h_o, b_o) = req_http(&daemon, "OPTIONS /api/v2/rpc", &oh, None)?;
    assert_eq!(st_o, 204);
    assert!(b_o.is_empty());
    assert_cors(&h_o, orig);
    assert!(h_o.contains("Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n"));
    assert!(h_o.contains(
        "Access-Control-Allow-Headers: Authorization, Content-Type, Last-Event-ID, X-Fes2-Token\r\n"
    ));
    assert!(h_o.contains("Access-Control-Max-Age: 600\r\n"));

    // Validated Origin receives CORS headers on 401, 400, 413, SSE 200, and 503 responses.
    let (st_401, h_401, _) = req_http(&daemon, "GET /api/v2/whoami", &oh, None)?;
    assert_eq!(st_401, 401);
    assert_cors(&h_401, orig);

    let aj = format!("{oh}Authorization: Bearer {tok}\r\nContent-Type: application/json\r\n");
    let (st_400, h_400, _) = req_http(&daemon, "POST /api/v2/rpc", &aj, Some("{bad"))?;
    assert_eq!(st_400, 400);
    assert_cors(&h_400, orig);

    let big = format!("{aj}Content-Length: 5000000\r\n");
    let (st_413, h_413, _) = req_http(&daemon, "POST /api/v2/rpc", &big, None)?;
    assert_eq!(st_413, 413);
    assert_cors(&h_413, orig);

    daemon.set_concurrency_limits(4, 1);
    let (_s1, _r1, h_sse) = open_sse_raw(&daemon, &tok, "", &oh)?;
    assert_cors(&h_sse, orig);
    let ah = format!("{oh}Authorization: Bearer {tok}\r\n");
    let (st_503, h_503, _) = req_http(&daemon, "GET /api/v2/events", &ah, None)?;
    assert_eq!(st_503, 503);
    assert_cors(&h_503, orig);

    drop((_r1, _s1));
    daemon.shutdown();
    Ok(())
}

#[test]
fn browser_session_whoami_and_logout_revokes_cookie() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let orig = "http://localhost:5173";
    let daemon = start_daemon_with_origins(
        daemon_cfg(tmp.path(), Some(Arc::new(PublicReaderAuthorizer))),
        &[orig.into()],
    )?;
    let rtok = daemon.issue_token("reader-agent")?;
    let sh = format!("Origin: {orig}\r\nAuthorization: Bearer {rtok}\r\n");
    let (st_s, h_s, _) = req_http(&daemon, "POST /auth/session", &sh, Some(""))?;
    assert_eq!(st_s, 200);
    assert_cors(&h_s, orig);
    let cookie = h_s
        .lines()
        .find_map(|l| l.strip_prefix("Set-Cookie: "))
        .and_then(|v| v.split(';').next())
        .expect("cookie");

    let ch = format!("Origin: {orig}\r\nCookie: {cookie}\r\n");
    let (st_w, h_w, b_w) = req_http(&daemon, "GET /api/v2/whoami", &ch, None)?;
    assert_eq!(st_w, 200);
    assert_cors(&h_w, orig);
    let expected_who = json!({
        "ok": true,
        "principal": { "subject": "reader-agent", "auth_mode": "token" },
        "library": "ui-surface"
    });
    assert_eq!(serde_json::from_str::<Value>(&b_w)?, expected_who);

    let (st_g, h_g, _) = req_http(&daemon, "GET /auth/logout", &ch, None)?;
    assert_eq!(st_g, 405);
    assert!(h_g.contains("Allow: POST\r\n"));
    assert_cors(&h_g, orig);

    let (st_lo, h_lo, b_lo) = req_http(&daemon, "POST /auth/logout", &ch, Some(""))?;
    assert_eq!(st_lo, 200);
    assert_cors(&h_lo, orig);
    let clear = "Set-Cookie: fes2_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/\r\n";
    assert!(h_lo.contains(clear));
    assert_eq!(
        serde_json::from_str::<Value>(&b_lo)?,
        json!({ "ok": true, "logged_out": true })
    );

    let (st_after, _, _) = req_http(&daemon, "GET /api/v2/whoami", &ch, None)?;
    assert_eq!(st_after, 401);
    daemon.shutdown();
    Ok(())
}

#[test]
fn http_batch_rpc_ordering_concurrency_errors_and_sse() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(tmp.path(), None))?;
    let tok = daemon.token().to_owned();
    let hdrs = format!("Authorization: Bearer {tok}\r\nContent-Type: application/json\r\n");

    let too_many: Vec<Value> = (0..65).map(|_| json!({ "op": "health" })).collect();
    for bad in ["[]".into(), serde_json::to_string(&too_many)?, "{}".into()] {
        let (st, _, _) = req_http(&daemon, "POST /api/v2/rpc/batch", &hdrs, Some(&bad))?;
        assert_eq!(st, 400);
    }

    let (_ss, mut sr, _) = open_sse_raw(&daemon, &tok, "", "")?;
    let batch = json!([
        { "op": "create", "params": { "kb": "public", "entry_type": "note", "id": "b-1", "title": "Batch", "body": "Init." } },
        { "op": "patch", "params": { "kb": "public", "id": "b-1", "ops": [{ "Set": { "field": "summary", "value": "Patched" } }] } },
        { "op": "get", "params": { "kb": "public", "id": "missing" } },
        { "op": "get", "params": { "kb": "public", "id": "b-1" } },
        { "op": "health" }
    ])
    .to_string();
    let (st_b, _, body_b) = req_http(&daemon, "POST /api/v2/rpc/batch", &hdrs, Some(&batch))?;
    assert_eq!(st_b, 200);
    let res: Vec<Value> = serde_json::from_str(&body_b)?;
    assert_eq!(res.len(), 5);
    assert_eq!(
        (res[0]["ok"].as_bool(), res[1]["ok"].as_bool()),
        (Some(true), Some(true))
    );
    assert_eq!(
        (res[2]["ok"].as_bool(), res[2]["error"]["code"].as_str()),
        (Some(false), Some("NOT_FOUND"))
    );
    assert_eq!(res[3]["result"]["fields"]["summary"], "Patched");
    assert_eq!(res[4]["ok"], true);

    let (evts, _) = read_sse(&mut sr, Duration::from_secs(2), |f, _| f.len() >= 2);
    assert!(evts
        .iter()
        .any(|e| e.event == "entry.created" && e.data["id"] == "b-1"));
    assert!(evts
        .iter()
        .any(|e| e.event == "entry.patched" && e.data["id"] == "b-1"));

    // Read-only batch executes via EngineReadSession while write coordinator lock is held.
    let locked = Arc::new(Barrier::new(2));
    let release = Arc::new(AtomicBool::new(false));
    std::thread::scope(|scope| {
        let (d_ref, l_c, r_c) = (&daemon, Arc::clone(&locked), Arc::clone(&release));
        let holder = scope.spawn(move || {
            d_ref
                .with_write_session_lock(|_| {
                    l_c.wait();
                    let until = Instant::now() + Duration::from_secs(5);
                    while !r_c.load(Ordering::Acquire) && Instant::now() < until {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                })
                .expect("lock");
        });
        locked.wait();
        let ro =
            json!([{ "op": "health" }, { "op": "get", "params": { "kb": "public", "id": "b-1" } }])
                .to_string();
        let (st, _, b) = req_http(d_ref, "POST /api/v2/rpc/batch", &hdrs, Some(&ro)).expect("ro");
        assert_eq!(st, 200);
        let ro_res: Vec<Value> = serde_json::from_str(&b).expect("json");
        assert!(ro_res.len() == 2 && ro_res[0]["ok"] == true && ro_res[1]["ok"] == true);
        release.store(true, Ordering::Release);
        holder.join().expect("join");
    });

    drop((sr, _ss));
    daemon.shutdown();
    Ok(())
}

#[test]
fn sse_enriched_envelope_keepalive_ping_and_last_event_id_replay() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(
        tmp.path(),
        Some(Arc::new(PublicReaderAuthorizer)),
    ))?;
    daemon.set_sse_keepalive_interval(Duration::from_millis(120));
    let admin = daemon.issue_token("admin")?;
    let reader = daemon.issue_token("reader-agent")?;

    let bad_h = format!("Authorization: Bearer {reader}\r\nLast-Event-ID: bogus\r\n");
    assert_eq!(
        req_http(&daemon, "GET /api/v2/events", &bad_h, None)?.0,
        400
    );

    let (_ps, mut pr, _) = open_sse_raw(&daemon, &reader, "", "")?;
    let (_, pings) = read_sse(&mut pr, Duration::from_secs(2), |_, p| p >= 1);
    assert!(pings >= 1, "expected ': ping' keepalive");
    drop((pr, _ps));

    let _ = create_note(&daemon, &admin, "public", "r-1")?;
    let _ = create_note(&daemon, &admin, "secret", "s-hidden")?;
    let r2_hash = create_note(&daemon, &admin, "public", "r-2")?;
    let dry_mv = Request::Move(MoveRequest {
        kb: Some("public".into()),
        id: "r-2".into(),
        new_rel_path: "notes/r-2-moved.md".into(),
        expect_hash: Some(r2_hash),
        dry_run: true,
        force: false,
    });
    assert_eq!(post_rpc(&daemon, &admin, &dry_mv)?["ok"], true);
    let patch = Request::Patch(PatchRequest {
        kb: Some("public".into()),
        id: "r-2".into(),
        ops: vec![PatchOp::Set {
            field: "summary".into(),
            value: json!("Patched"),
        }],
        ..Default::default()
    });
    assert_eq!(post_rpc(&daemon, &admin, &patch)?["ok"], true);

    // Last-Event-ID: 1 replays seq 3 & 4 for reader-agent, withholding secret seq 2.
    let (_rs, mut rr, _) = open_sse_raw(&daemon, &reader, "", "Last-Event-ID: 1\r\n")?;
    let (rep, _) = read_sse(&mut rr, Duration::from_secs(2), |f, _| f.len() >= 2);
    assert_eq!(rep.len(), 2);
    assert_eq!(
        (rep[0].id, rep[0].event.as_str()),
        (Some(3), "entry.created")
    );
    assert_eq!(
        (rep[0].data["seq"].as_u64(), rep[0].data["op"].as_str()),
        (Some(3), Some("entry.created"))
    );
    assert_eq!(
        (rep[0].data["kb"].as_str(), rep[0].data["id"].as_str()),
        (Some("public"), Some("r-2"))
    );
    assert_eq!(rep[0].data["actor"], "admin");
    assert!(rep[0].data["changed_layers"].is_array());
    assert!(chrono::DateTime::parse_from_rfc3339(rep[0].data["ts"].as_str().expect("ts")).is_ok());
    assert_eq!(
        (rep[1].id, rep[1].event.as_str()),
        (Some(4), "entry.patched")
    );
    assert!(rep
        .iter()
        .all(|f| !f.data.to_string().contains("s-hidden") && f.event != "entry.moved"));
    drop((rr, _rs));

    let (_qs, mut qr, _) = open_sse_raw(&daemon, &reader, "?since_seq=3&kb=public", "")?;
    let (qsf, _) = read_sse(&mut qr, Duration::from_secs(2), |f, _| !f.is_empty());
    assert_eq!((qsf.len(), qsf[0].id), (1, Some(4)));
    drop((qr, _qs));

    daemon.set_sse_replay_capacity(2);
    // Evicted seq 2 is `secret`, so reader at Last-Event-ID: 1 missed nothing visible and replays [3, 4].
    let (_ns, mut nr, _) = open_sse_raw(&daemon, &reader, "", "Last-Event-ID: 1\r\n")?;
    let (no_spurious, _) = read_sse(&mut nr, Duration::from_secs(2), |f, _| f.len() >= 2);
    assert_eq!((no_spurious.len(), no_spurious[0].id), (2, Some(3)));
    drop((nr, _ns));

    // Reader at Last-Event-ID: 0 missed evicted public seq 1 -> stream.resync_required.
    let (_es, mut er, _) = open_sse_raw(&daemon, &reader, "", "Last-Event-ID: 0\r\n")?;
    let (resync, _) = read_sse(&mut er, Duration::from_secs(2), |f, _| !f.is_empty());
    assert_eq!(
        (resync.len(), resync[0].event.as_str()),
        (1, "stream.resync_required")
    );
    assert_eq!(resync[0].data, json!({ "seq": 4, "oldest_available": 3 }));
    drop((er, _es));
    daemon.shutdown();
    Ok(())
}

#[test]
fn discovery_routes_and_schema_json_validation() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(tmp.path(), None))?;
    let tok = daemon.token().to_owned();
    let auth = format!("Authorization: Bearer {tok}\r\n");

    let (st_d, _, body_d) = req_http(&daemon, "GET /api/v2", &auth, None)?;
    assert_eq!(st_d, 200);
    let disc: Value = serde_json::from_str(&body_d)?;
    let paths: BTreeSet<&str> = disc["routes"]
        .as_array()
        .expect("routes")
        .iter()
        .filter_map(|r| r["path"].as_str())
        .collect();
    for route in [
        "/auth/session",
        "/auth/logout",
        "/api/v2",
        "/api/v2/whoami",
        "/api/v2/health",
        "/api/v2/schema.json",
        "/api/v2/rpc",
        "/api/v2/rpc/batch",
        "/api/v2/events",
        "/mcp",
    ] {
        assert!(paths.contains(route), "missing route {route}");
    }
    let rpc_ops = disc["rpc_ops"].as_object().expect("rpc_ops");
    for &op in Request::http_rpc_op_names() {
        assert!(rpc_ops.contains_key(op), "discovery missing rpc_op '{op}'");
    }

    let (st_s, h_s, body_s) = req_http(&daemon, "GET /api/v2/schema.json", &auth, None)?;
    assert_eq!(st_s, 200);
    assert!(h_s.contains("Content-Type: application/schema+json\r\n"));
    let schema: Value = serde_json::from_str(&body_s)?;
    let defs = schema["$defs"].as_object().expect("$defs object");
    for name in ["Request", "Outcome", "FesError", "PatchOp", "RpcEnvelope"] {
        assert!(defs.contains_key(name), "schema $defs missing {name}");
    }
    let schema_ops: BTreeSet<&str> = defs["Request"]["oneOf"]
        .as_array()
        .expect("Request oneOf")
        .iter()
        .filter_map(|v| v["properties"]["op"]["const"].as_str())
        .collect();
    for &op in Request::http_rpc_op_names() {
        assert!(schema_ops.contains(op), "schema missing Request op '{op}'");
    }

    let env_props = &defs["RpcEnvelope"]["properties"];
    let err_props = &defs["FesError"]["properties"];
    let get = |id: &str| {
        Request::Get(GetRequest {
            kb: Some("public".into()),
            id: id.into(),
            ..Default::default()
        })
    };
    let live_get = get("p-seed");
    assert!(schema_ops.contains(serde_json::to_value(&live_get)?["op"].as_str().expect("op")));
    let ok_env = post_rpc(&daemon, &tok, &live_get)?;
    let env_obj = ok_env.as_object().expect("env");
    assert!(env_obj.keys().all(|k| env_props.get(k).is_some()));
    let q_ok = post_rpc(&daemon, &tok, &Request::Query(QueryRequest::default()))?;
    assert_eq!(q_ok["ok"], true);
    let err_env = post_rpc(&daemon, &tok, &get("missing"))?;
    assert_eq!(err_env["ok"], false);
    for key in err_env["error"].as_object().expect("err").keys() {
        assert!(err_props.get(key).is_some(), "missing '{key}'");
    }
    daemon.shutdown();
    Ok(())
}
