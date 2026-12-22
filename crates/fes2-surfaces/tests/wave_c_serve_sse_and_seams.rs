#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, InitRequest, InitTemplate, OrientRequest, Principal,
    QueueClaimRequest, QueueHeartbeatRequest, QueuePullNextRequest, QueueReleaseRequest,
    QueueReviewRequest, QueueSubmitRequest, QueueTransitionRequest, Request, ReviewVerdict,
};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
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

fn post_rpc(daemon: &DaemonHandle, tok: &str, req: &Request) -> Result<Value, Box<dyn Error>> {
    let body = serde_json::to_string(req)?;
    let host = daemon.http_addr();
    let raw = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut s = daemon.open_http_pair_stream()?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.write_all(raw.as_bytes())?;
    s.flush()?;
    let mut resp = String::new();
    s.read_to_string(&mut resp)?;
    let (_, resp_body) = resp
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("bad HTTP response: {resp}"))?;
    Ok(serde_json::from_str(resp_body)?)
}

fn open_sse(
    daemon: &DaemonHandle,
    tok: &str,
    query: &str,
    extra: &str,
) -> Result<(UnixStream, BufReader<UnixStream>), Box<dyn Error>> {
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
        "library = \"wave-c-sse\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    let mut task_fields = BTreeMap::new();
    task_fields.insert("kind".into(), json!("feature"));
    task_fields.insert("status".into(), json!("accepted"));
    for (id, title) in [("task-1", "Task One"), ("task-2", "Task Two")] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some("public".into()),
            entry_type: "backlog_item".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: task_fields.clone(),
            body: "Body.".into(),
            dry_run: false,
        }))?;
    }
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

fn await_fs_synced(
    reader: &mut BufReader<UnixStream>,
    mut pred: impl FnMut(&Value) -> bool,
) -> Result<(SseFrameList, Value), Box<dyn Error>> {
    let evts = read_sse_until(reader, Duration::from_secs(3), |list| {
        list.iter().any(|(n, v)| n == "fs.synced" && pred(v))
    });
    let matched = evts
        .iter()
        .find(|(n, v)| n == "fs.synced" && pred(v))
        .map(|(_, v)| v.clone())
        .ok_or("expected matching fs.synced SSE frame")?;
    Ok((evts, matched))
}

#[test]
fn fs_synced_emits_read_scope_filtered_changed_and_removed_ids_and_paths() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(
        tmp.path(),
        Some(Arc::new(PublicReaderAuthorizer)),
    ))?;
    let admin = daemon.issue_token("admin")?;
    let reader = daemon.issue_token("reader-agent")?;
    let (_rs, mut r_sse) = open_sse(&daemon, &reader, "", "")?;
    let (_as, mut a_sse) = open_sse(&daemon, &admin, "", "")?;

    // 1. External create inside `secret`: admin receives changed_ids/changed_paths, reader gets 0 leaks.
    std::fs::create_dir_all(tmp.path().join("secret/notes"))?;
    let sec_new = tmp.path().join("secret/notes/sec-live.md");
    std::fs::write(
        &sec_new,
        "---\nid: sec-live\ntitle: Secret Live\ntype: note\n---\nClassified.\n",
    )?;
    let (_, sec_sync) = await_fs_synced(&mut a_sse, |v| v["kb"] == "secret")?;
    assert_eq!(sec_sync["changed_ids"], json!(["sec-live"]));
    assert_eq!(sec_sync["removed_ids"], json!([]));
    assert_eq!(sec_sync["changed_paths"], json!(["notes/sec-live.md"]));

    // 2. External create -> in-place edit -> ID rename -> delete in `public`.
    let pub_ext = tmp.path().join("public/notes-ext.md");
    std::fs::write(
        &pub_ext,
        "---\nid: pub-ext-1\ntitle: External Public\ntype: component\nkind: module\n---\nHello.\n",
    )?;
    let (r_ev1, pub_add) = await_fs_synced(&mut r_sse, |v| v["kb"] == "public")?;
    assert_eq!(pub_add["changed_ids"], json!(["pub-ext-1"]));
    assert_eq!(pub_add["removed_ids"], json!([]));
    assert_eq!(pub_add["changed_paths"], json!(["notes-ext.md"]));

    // In-place edit preserving `id: pub-ext-1` MUST emit changed_ids ONLY (never removed_ids!).
    std::fs::write(
        &pub_ext,
        "---\nid: pub-ext-1\ntitle: Edited In Place\ntype: component\nkind: module\n---\nEdited body prose.\n",
    )?;
    let (r_ev_edit, pub_edit) =
        await_fs_synced(&mut r_sse, |v| v["changed_ids"] == json!(["pub-ext-1"]))?;
    assert_eq!(pub_edit["removed_ids"], json!([]));
    assert_eq!(pub_edit["changed_paths"], json!(["notes-ext.md"]));

    std::fs::write(
        &pub_ext,
        "---\nid: pub-ext-renamed\ntitle: Renamed\ntype: component\nkind: module\n---\nUpdated.\n",
    )?;
    let (r_ev_ren, pub_ren) = await_fs_synced(&mut r_sse, |v| {
        v["changed_ids"] == json!(["pub-ext-renamed"])
    })?;
    assert_eq!(pub_ren["removed_ids"], json!(["pub-ext-1"]));
    assert_eq!(pub_ren["changed_paths"], json!(["notes-ext.md"]));

    std::fs::remove_file(&pub_ext)?;
    let (r_ev2, pub_del) = await_fs_synced(&mut r_sse, |v| {
        v["removed_ids"] == json!(["pub-ext-renamed"])
    })?;
    assert_eq!(pub_del["changed_ids"], json!([]));
    assert_eq!(pub_del["changed_paths"], json!(["notes-ext.md"]));

    // 3. Replay from Last-Event-ID: 1 for reader-agent also omits all `secret` fs.synced events.
    let (_rep_s, mut rep_r) = open_sse(&daemon, &reader, "", "Last-Event-ID: 1\r\n")?;
    let rep_evts = read_sse_until(&mut rep_r, Duration::from_millis(400), |e| e.len() >= 4);
    assert_eq!(rep_evts.len(), 4);
    for (_, val) in r_ev1
        .iter()
        .chain(r_ev_edit.iter())
        .chain(r_ev_ren.iter())
        .chain(r_ev2.iter())
        .chain(rep_evts.iter())
    {
        let s = val.to_string();
        assert!(
            !s.contains("secret") && !s.contains("sec-live"),
            "leaked: {s}"
        );
    }
    drop((rep_r, _rep_s, r_sse, _rs, a_sse, _as));
    daemon.shutdown();
    Ok(())
}

fn build_lease_ops() -> [Request; 8] {
    [
        Request::Orient(OrientRequest {
            kb: Some("public".into()),
            id: Some("task-1".into()),
            claim_worker: Some("w-1".into()),
            claim_ttl_secs: Some(300),
            ..Default::default()
        }),
        Request::QueueRelease(QueueReleaseRequest {
            kb: Some("public".into()),
            id: "task-1".into(),
            worker_id: Some("w-1".into()),
            force: false,
        }),
        Request::QueueClaim(QueueClaimRequest {
            kb: Some("public".into()),
            id: "task-1".into(),
            worker_id: "w-1".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }),
        Request::QueueHeartbeat(QueueHeartbeatRequest {
            kb: Some("public".into()),
            id: "task-1".into(),
            worker_id: "w-1".into(),
            ttl_secs: Some(300),
        }),
        Request::QueueSubmit(QueueSubmitRequest {
            kb: Some("public".into()),
            id: "task-1".into(),
            worker_id: Some("w-1".into()),
            note: Some("ready for review".into()),
            expect_hash: None,
            force: false,
        }),
        Request::QueueReview(QueueReviewRequest {
            kb: Some("public".into()),
            id: "task-1".into(),
            verdict: ReviewVerdict::ChangesRequested,
            reviewer: Some("rev-1".into()),
            reason: Some("add test".into()),
            expect_hash: None,
            force: false,
        }),
        Request::QueuePullNext(QueuePullNextRequest {
            kb: Some("public".into()),
            worker_id: Some("w-2".into()),
            ..Default::default()
        }),
        Request::QueueTransition(QueueTransitionRequest {
            kb: Some("public".into()),
            id: "task-2".into(),
            to_status: "in_progress".into(),
            worker_id: Some("w-2".into()),
            reason: None,
            expect_hash: None,
            release_lease: true,
            force: true,
        }),
    ]
}

#[test]
fn lease_changed_schema_is_normalized_across_queue_and_orient_ops() -> TestResult {
    let tmp = TempDir::new()?;
    seed_two_kbs(tmp.path())?;
    let daemon = start_daemon(daemon_cfg(tmp.path(), None))?;
    let tok = daemon.token().to_owned();
    let (_ss, mut sr) = open_sse(&daemon, &tok, "", "")?;

    // Percent-encoded SSE query filter (?kb=pub%6Cic) also matches normalized lease.changed events.
    let (_qs, mut qr) = open_sse(&daemon, &tok, "?kb=pub%6Cic", "")?;

    for req in &build_lease_ops() {
        let resp = post_rpc(&daemon, &tok, req)?;
        assert_eq!(resp["ok"], true, "req failed: {req:?} -> {resp}");
    }

    // The `leases.db` watcher may report the same changes again, in between, as `external_watch`.
    let from_request =
        |(n, v): &&(String, Value)| n == "lease.changed" && v["source"] != "external_watch";
    let evts = read_sse_until(&mut sr, Duration::from_secs(10), |f| {
        f.iter().filter(from_request).count() >= 8
    });
    let q_evts = read_sse_until(&mut qr, Duration::from_secs(10), |f| {
        f.iter().filter(from_request).count() >= 8
    });
    assert_eq!(q_evts.iter().filter(from_request).count(), 8);
    assert!(q_evts.iter().all(|(n, _)| n == "lease.changed"));

    let leases: Vec<&Value> = evts.iter().filter(from_request).map(|(_, v)| v).collect();
    assert_eq!(leases.len(), 8);
    assert_eq!(
        (
            leases[0]["action"].as_str(),
            leases[0]["worker_id"].as_str()
        ),
        (Some("claim"), Some("w-1"))
    );
    assert_eq!(
        (
            leases[1]["action"].as_str(),
            &leases[1]["lease"],
            &leases[1]["worker_id"]
        ),
        (Some("released"), &Value::Null, &Value::Null)
    );
    assert_eq!(
        (leases[5]["action"].as_str(), leases[5]["verdict"].as_str()),
        (Some("review:changes_requested"), Some("changes_requested"))
    );
    assert_eq!(
        (
            leases[6]["action"].as_str(),
            leases[6]["worker_id"].as_str(),
            leases[6]["claimed"].as_bool(),
            leases[6]["item"]["id"].as_str(),
        ),
        (Some("claimed"), Some("w-2"), Some(true), Some("task-1"))
    );
    for payload in leases {
        assert_eq!(payload["library"], "wave-c-sse");
        assert_eq!(payload["kb"], "public");
        assert!(payload["id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(payload["action"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(payload.get("lease").is_some(), "missing lease: {payload}");
        assert!(
            payload.get("worker_id").is_some(),
            "missing worker_id: {payload}"
        );
    }
    drop((qr, _qs, sr, _ss));
    daemon.shutdown();
    Ok(())
}
