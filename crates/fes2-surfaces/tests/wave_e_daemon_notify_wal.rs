#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, GetRequest, InitRequest, InitTemplate, LintRequest,
    NeighborsRequest, OrientRequest, Principal, QueryRequest, QueueBoardRequest, QueueReadyRequest,
    Request, SchemaRequest,
};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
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

fn post_json(
    daemon: &DaemonHandle,
    path: &str,
    token: &str,
    body: &str,
) -> Result<Value, Box<dyn Error>> {
    let host = daemon.http_addr().to_string();
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = daemon.open_http_pair_stream()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(raw.as_bytes())?;
    stream.flush()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (_, resp_body) = resp
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("malformed HTTP response: {resp}"))?;
    Ok(serde_json::from_str(resp_body)?)
}

fn post_rpc(daemon: &DaemonHandle, token: &str, req: &Request) -> Result<Value, Box<dyn Error>> {
    post_json(daemon, "/api/v2/rpc", token, &serde_json::to_string(req)?)
}

fn open_sse(
    daemon: &DaemonHandle,
    token: &str,
    query: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
    let host = daemon.http_addr().to_string();
    let req = format!(
        "GET /api/v2/events{query} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
    );
    let mut stream = daemon.open_http_pair_stream()?;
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
    reader
        .get_ref()
        .set_read_timeout(Some(Duration::from_millis(200)))?;
    Ok((stream, reader))
}

fn read_sse_events_until<F>(
    reader: &mut BufReader<UnixStream>,
    timeout: Duration,
    mut stop: F,
) -> Vec<(String, Value)>
where
    F: FnMut(&[(String, Value)]) -> bool,
{
    let deadline = Instant::now() + timeout;
    let mut events = Vec::new();
    let mut cur_event: Option<String> = None;
    while Instant::now() < deadline && !stop(&events) {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                if let Some(name) = trimmed.strip_prefix("event: ") {
                    cur_event = Some(name.to_owned());
                } else if let Some(data) = trimmed.strip_prefix("data: ") {
                    if let Some(name) = cur_event.take() {
                        let parsed = serde_json::from_str(data).unwrap_or(Value::Null);
                        events.push((name, parsed));
                    }
                }
            }
            Err(_) => continue,
        }
    }
    events
}

fn seed_two_kbs(root: &Path, cache: &Path) -> TestResult {
    let engine = Engine::new(root).with_cache_dir(cache);
    for name in ["public", "secret"] {
        engine.execute(Request::Init(InitRequest {
            dir: root.join(name),
            name: Some(name.into()),
            template: InitTemplate::Notes,
        }))?;
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"wave-e-wal\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    for (kb, id, title) in [
        ("public", "p-1", "Public Overview"),
        ("public", "p-2", "Public Guide"),
        ("secret", "s-1", "Secret Design"),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: Some(format!("Summary for {id}")),
            tags: vec!["wal".into()],
            fields: BTreeMap::new(),
            body: format!("Body text for {kb}:{id}."),
            dry_run: false,
        }))?;
    }
    Ok(())
}

fn build_worker_read_request(worker_idx: usize) -> Request {
    match worker_idx % 8 {
        0 => Request::Health,
        1 => Request::Query(QueryRequest {
            text: Some("Overview".into()),
            ..QueryRequest::default()
        }),
        2 => Request::Get(GetRequest {
            kb: Some("public".into()),
            id: "p-1".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: false,
            with_meta_fields: false,
            outline: false,
        }),
        3 => Request::Orient(OrientRequest {
            kb: Some("public".into()),
            ..OrientRequest::default()
        }),
        4 => Request::Neighbors(NeighborsRequest {
            kb: Some("public".into()),
            id: "p-1".into(),
            depth: Some(1),
            direction: Some("both".into()),
            relations: Vec::new(),
            limit: Some(10),
        }),
        5 => Request::Schema(SchemaRequest {
            kb: Some("public".into()),
            entry_type: None,
        }),
        6 => Request::QueueBoard(QueueBoardRequest {
            kb: Some("public".into()),
            ..QueueBoardRequest::default()
        }),
        _ => Request::Lint(LintRequest {
            kb: Some("public".into()),
            ..LintRequest::default()
        }),
    }
}

fn assert_concurrent_reader_worker(
    daemon: &DaemonHandle,
    worker_idx: usize,
    admin_tok: &str,
    reader_tok: &str,
) -> Result<(), String> {
    let req = build_worker_read_request(worker_idx);
    let resp = post_rpc(daemon, admin_tok, &req).map_err(|e| format!("admin read RPC: {e}"))?;
    if resp["ok"] != true {
        return Err(format!("worker {worker_idx} failed: {resp}"));
    }

    let q_reader = post_rpc(daemon, reader_tok, &Request::Query(QueryRequest::default()))
        .map_err(|e| format!("reader query: {e}"))?;
    if q_reader["ok"] != true {
        return Err(format!("reader query not ok: {q_reader}"));
    }
    let hits = q_reader["result"]["hits"]
        .as_array()
        .ok_or_else(|| format!("missing hits array in {q_reader}"))?;
    if hits.len() != 2 || !hits.iter().all(|h| h["kb"] == "public") {
        return Err(format!("unexpected reader hits: {hits:?}"));
    }

    let denied = post_rpc(
        daemon,
        reader_tok,
        &Request::Get(GetRequest {
            kb: Some("secret".into()),
            id: "s-1".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: false,
            with_meta_fields: false,
            outline: false,
        }),
    )
    .map_err(|e| format!("secret get rpc transport: {e}"))?;
    if denied["ok"] != false || denied["error"]["code"] != "PERMISSION_DENIED" {
        return Err(format!("expected PERMISSION_DENIED, got: {denied}"));
    }
    Ok(())
}

#[test]
fn concurrent_daemon_reads_bypass_write_session_lock_and_preserve_authz() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    seed_two_kbs(tmp.path(), &cache)?;

    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;

    let admin_tok = daemon.issue_token("admin")?;
    let reader_tok = daemon.issue_token("reader-agent")?;
    let write_lock_acquired = Arc::new(Barrier::new(2));
    let release_write_lock = Arc::new(AtomicBool::new(false));

    struct ReleaseOnDrop(Arc<AtomicBool>);
    impl Drop for ReleaseOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    std::thread::scope(|scope| {
        let daemon_ref = &daemon;
        let locked_c = Arc::clone(&write_lock_acquired);
        let release_c = Arc::clone(&release_write_lock);

        let lock_holder = scope.spawn(move || {
            daemon_ref
                .with_write_session_lock(|_sess| {
                    locked_c.wait();
                    let deadline = Instant::now() + Duration::from_secs(15);
                    while !release_c.load(Ordering::Acquire) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                })
                .expect("write session lock should succeed");
        });

        let _guard = ReleaseOnDrop(Arc::clone(&release_write_lock));
        write_lock_acquired.wait();

        let start_reads = Arc::new(Barrier::new(8));
        let mut workers = Vec::new();
        for worker_idx in 0..8 {
            let start_c = Arc::clone(&start_reads);
            let admin_t = admin_tok.clone();
            let reader_t = reader_tok.clone();
            workers.push(scope.spawn(move || {
                start_c.wait();
                assert_concurrent_reader_worker(daemon_ref, worker_idx, &admin_t, &reader_t)
                    .expect("concurrent reader worker failed");
            }));
        }

        let mcp_body = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "kb_get", "arguments": { "kb": "public", "id": "p-2" } }
        })
        .to_string();
        let mcp_resp = post_json(daemon_ref, "/mcp", &reader_tok, &mcp_body)
            .expect("HTTP MCP read failed while write lock held");
        assert_eq!(mcp_resp["result"]["isError"], false);

        for w in workers {
            w.join().expect("reader thread panicked");
        }
        drop(_guard);
        lock_holder.join().expect("lock holder panicked");
    });

    let created = post_rpc(
        &daemon,
        &admin_tok,
        &Request::Create(CreateRequest {
            kb: Some("public".into()),
            entry_type: "note".into(),
            id: Some("p-fresh".into()),
            title: "Fresh WAL Visibility".into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Committed immediately.".into(),
            dry_run: false,
        }),
    )?;
    assert_eq!(created["ok"], true);

    let got = post_rpc(
        &daemon,
        &reader_tok,
        &Request::Get(GetRequest {
            kb: Some("public".into()),
            id: "p-fresh".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: true,
            with_meta_fields: false,
            outline: false,
        }),
    )?;
    assert_eq!(got["ok"], true);
    assert_eq!(got["result"]["title"], "Fresh WAL Visibility");

    daemon.shutdown();
    Ok(())
}

#[test]
fn notify_watcher_detects_external_md_edit_without_polling_and_shuts_down_cleanly() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    seed_two_kbs(tmp.path(), &cache)?;

    // Set fallback sweep to 60s so blind polling cannot possibly fire during this test.
    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;
    let admin_tok = daemon.issue_token("admin")?;
    let reader_tok = daemon.issue_token("reader-agent")?;
    let (_r_stream, mut r_sse) = open_sse(&daemon, &reader_tok, "")?;
    let (_a_stream, mut a_sse) = open_sse(&daemon, &admin_tok, "")?;

    // Noise paths inside ignored dirs/temp prefixes must not emit fs.synced.
    std::fs::create_dir_all(tmp.path().join("public/.git"))?;
    std::fs::write(tmp.path().join("public/.git/index"), "noise")?;
    std::fs::create_dir_all(tmp.path().join("public/.kb/cache"))?;
    std::fs::write(tmp.path().join("public/.kb/cache/temp.db"), "noise")?;
    std::fs::write(tmp.path().join("public/notes/.fes2-tmp-99.md"), "tmp")?;

    // 1. External edit in secret KB -> detected rapidly via OS notify, scoped to secret only.
    std::fs::write(
        tmp.path().join("secret/notes/ext-secret.md"),
        "---\nid: ext-secret\ntitle: External Secret Note\ntype: note\n---\nTop secret.\n",
    )?;
    let admin_evts = read_sse_events_until(&mut a_sse, Duration::from_secs(3), |evts| {
        evts.iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "secret")
    });
    assert!(
        admin_evts
            .iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "secret"),
        "expected OS notify fs.synced for secret KB within 3s (fallback is 60s), got: {admin_evts:?}"
    );

    // 2. External edit in public KB -> detected rapidly via OS notify and delivered to reader-agent.
    std::fs::write(
        tmp.path().join("public/notes/ext-public.md"),
        "---\nid: ext-public\ntitle: External Public Note\ntype: note\n---\nVisible via notify.\n",
    )?;
    let reader_evts = read_sse_events_until(&mut r_sse, Duration::from_secs(3), |evts| {
        evts.iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "public")
    });
    assert!(
        reader_evts
            .iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "public"),
        "expected OS notify fs.synced for public KB within 3s, got: {reader_evts:?}"
    );
    assert!(
        !reader_evts.iter().any(|(_, v)| v["kb"] == "secret"),
        "secret KB fs.synced leaked to public reader: {reader_evts:?}"
    );

    // Confirm concurrent WAL read pool immediately serves the externally added note.
    let got = post_rpc(
        &daemon,
        &reader_tok,
        &Request::Get(GetRequest {
            kb: Some("public".into()),
            id: "ext-public".into(),
            max_body_lines: None,
            include_fields: true,
            from_index: true,
            with_meta_fields: false,
            outline: false,
        }),
    )?;
    assert_eq!(got["ok"], true);
    assert_eq!(got["result"]["title"], "External Public Note");

    // Clean shutdown must join all watcher/accept threads promptly without hanging.
    drop(r_sse);
    drop(_r_stream);
    drop(a_sse);
    drop(_a_stream);
    let shutdown_start = Instant::now();
    daemon.shutdown();
    assert!(
        shutdown_start.elapsed() < Duration::from_secs(2),
        "daemon shutdown took too long: {:?}",
        shutdown_start.elapsed()
    );
    Ok(())
}

#[test]
fn engine_read_session_rejects_mutations_and_claiming_orient() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    seed_two_kbs(tmp.path(), &cache)?;

    let session = Engine::new(tmp.path())
        .with_cache_dir(&cache)
        .open_session()?;
    let read_sess = session.open_read_session()?;

    let ok_ready = read_sess.execute(Request::QueueReady(QueueReadyRequest {
        kb: Some("public".into()),
        limit: 10,
        ..QueueReadyRequest::default()
    }))?;
    assert!(matches!(ok_ready, fes2_model::Outcome::QueueReady(_)));

    let err_claim = read_sess
        .execute(Request::Orient(OrientRequest {
            kb: Some("public".into()),
            id: Some("p-1".into()),
            claim_worker: Some("worker-1".into()),
            ..OrientRequest::default()
        }))
        .expect_err("claiming orient must be rejected by EngineReadSession");
    assert_eq!(err_claim.code, ErrorCode::InvalidArgument);

    let err_sync = read_sess
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .expect_err("sync must be rejected by EngineReadSession");
    assert_eq!(err_sync.code, ErrorCode::InvalidArgument);
    Ok(())
}
