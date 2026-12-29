//! Change feed part two: daemon live events share the SQLite change log's sequence, replay falls
//! back to the log when the in-memory ring is exhausted, and daemon-made lease changes are
//! announced once.

#![cfg(unix)]

use fes2::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_engine::Engine;
use fes2_model::{
    ChangesRequest, CreateRequest, InitRequest, InitTemplate, QueueClaimRequest, QueueParkRequest,
    QueueReleaseRequest, Request,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

pub(crate) type TestResult = Result<(), Box<dyn Error>>;

struct Fixture {
    _tmp: TempDir,
    kb: PathBuf,
    sock: PathBuf,
    daemon: DaemonHandle,
}

fn start_with_template(
    template: InitTemplate,
    sync_interval_ms: u64,
) -> Result<Fixture, Box<dyn Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let sock = tmp.path().join("fes2.sock");
    let token = tmp.path().join("serve.token");
    Engine::new(&kb)
        .with_cache_dir(&cache)
        .execute(Request::Init(InitRequest {
            dir: kb.clone(),
            name: Some("kb".into()),
            template,
        }))?;
    let daemon = start_daemon(DaemonConfig {
        cwd: kb.clone(),
        cache_dir: Some(cache),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock.clone()),
        token_file: Some(token),
        sync_interval_ms,
        authorizer: None,
    })?;
    Ok(Fixture {
        _tmp: tmp,
        kb,
        sock,
        daemon,
    })
}

pub(crate) struct Session {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Session {
    pub(crate) fn open(sock: &Path) -> Result<Self, Box<dyn Error>> {
        let writer = UnixStream::connect(sock)?;
        writer.set_read_timeout(Some(Duration::from_secs(5)))?;
        writer.set_write_timeout(Some(Duration::from_secs(5)))?;
        let reader = BufReader::new(writer.try_clone()?);
        Ok(Self { writer, reader })
    }

    pub(crate) fn send(&mut self, value: &Value) -> TestResult {
        writeln!(self.writer, "{value}")?;
        self.writer.flush()?;
        Ok(())
    }

    pub(crate) fn recv(&mut self) -> Result<Value, Box<dyn Error>> {
        let mut line = String::new();
        let n = self.reader.read_line(&mut line)?;
        if n == 0 {
            return Err("socket closed before a reply arrived".into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    fn recv_event(&mut self, wanted: impl Fn(&Value) -> bool) -> Result<Value, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        self.reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(200)))?;
        while Instant::now() < deadline {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => return Err("event stream closed early".into()),
                Ok(_) => {
                    let v: Value = serde_json::from_str(&line)?;
                    if v["op"] == "ping" {
                        continue;
                    }
                    if wanted(&v) {
                        return Ok(v);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err("timed out waiting for matching event".into())
    }

    pub(crate) fn events_for(&mut self, dur: Duration) -> Result<Vec<Value>, Box<dyn Error>> {
        let deadline = Instant::now() + dur;
        self.reader
            .get_ref()
            .set_read_timeout(Some(Duration::from_millis(100)))?;
        let mut out = Vec::new();
        while Instant::now() < deadline {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    let v: Value = serde_json::from_str(&line)?;
                    if v["op"] != "ping" {
                        out.push(v);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(out)
    }
}

pub(crate) fn rpc(kb: &Path, actor: Option<&str>, request: Request) -> Value {
    let mut obj = json!({ "cwd": kb, "request": request });
    if let Some(name) = actor {
        obj["principal"] = json!({ "actor": name, "auth_mode": "local" });
    }
    obj
}

fn create_note(id: &str) -> Request {
    Request::Create(CreateRequest {
        kb: Some("kb".into()),
        entry_type: "note".into(),
        id: Some(id.into()),
        title: id.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: "Body.".into(),
        dry_run: false,
    })
}

fn http_post_asset(daemon: &DaemonHandle, rel: &str, bytes: &[u8]) -> Result<u16, Box<dyn Error>> {
    let host = daemon.http_addr();
    let tok = daemon.token();
    let head = format!(
        "POST /api/v2/assets/kb/{rel} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    );
    let mut stream = daemon.open_http_pair_stream()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(head.as_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let status = resp
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("missing HTTP status")?;
    Ok(status)
}

#[test]
fn write_changes_subscribe_with_next_gets_only_second_change_with_next_log_seq() -> TestResult {
    let fx = start_with_template(InitTemplate::Notes, 60_000)?;
    let mut client = Session::open(&fx.sock)?;

    client.send(&rpc(&fx.kb, Some("ochre"), create_note("first")))?;
    assert_eq!(client.recv()?["ok"], true);

    client.send(&rpc(
        &fx.kb,
        None,
        Request::Changes(ChangesRequest::default()),
    ))?;
    let ch1 = client.recv()?;
    assert_eq!(ch1["ok"], true, "{ch1}");
    let changes1 = ch1["result"]["changes"].as_array().ok_or("changes")?;
    assert_eq!(changes1.len(), 1, "{ch1}");
    let first_seq = changes1[0]["seq"].as_u64().ok_or("first seq")?;
    let next_cursor = ch1["result"]["next"]
        .as_str()
        .ok_or("next cursor")?
        .to_owned();

    // Subscribe using the exact `<epoch>:<seq>` cursor returned by `changes`.
    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": { "since_seq": next_cursor } }))?;
    let ready = events.recv()?;
    assert_eq!(ready["op"], "stream.subscribed", "{ready}");

    client.send(&rpc(&fx.kb, Some("ochre"), create_note("second")))?;
    assert_eq!(client.recv()?["ok"], true);

    let got = events.events_for(Duration::from_millis(400))?;
    assert_eq!(
        got.len(),
        1,
        "subscriber should see only the second change: {got:?}"
    );
    assert_eq!(got[0]["op"], "entry.created");
    assert_eq!(got[0]["id"], "second");
    let live_seq = got[0]["seq"].as_u64().ok_or("live seq")?;
    assert_eq!(live_seq, first_seq + 1, "live seq must match next log seq");

    client.send(&rpc(
        &fx.kb,
        None,
        Request::Changes(ChangesRequest {
            since: Some(next_cursor),
            ..ChangesRequest::default()
        }),
    ))?;
    let ch2 = client.recv()?;
    let changes2 = ch2["result"]["changes"].as_array().ok_or("changes2")?;
    assert_eq!(changes2.len(), 1, "{ch2}");
    assert_eq!(changes2[0]["seq"].as_u64(), Some(live_seq));
    assert_eq!(changes2[0]["id"], "second");

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn claim_through_daemon_announces_each_lease_change_once() -> TestResult {
    let fx = start_with_template(InitTemplate::Software, 150)?;
    let mut client = Session::open(&fx.sock)?;

    let mut fields = BTreeMap::new();
    fields.insert("kind".into(), json!("bug"));
    fields.insert("status".into(), json!("accepted"));
    fields.insert("priority".into(), json!("high"));
    client.send(&rpc(
        &fx.kb,
        Some("planner"),
        Request::Create(CreateRequest {
            kb: Some("kb".into()),
            entry_type: "backlog_item".into(),
            id: Some("task-once".into()),
            title: "Task Once".into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Body.".into(),
            dry_run: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);

    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    assert_eq!(events.recv()?["op"], "stream.subscribed");

    client.send(&rpc(
        &fx.kb,
        Some("worker-1"),
        Request::QueueClaim(QueueClaimRequest {
            kb: Some("kb".into()),
            id: "task-once".into(),
            worker_id: "worker-1".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);

    // Wait well past the leases.db watcher debounce window (80ms..240ms).
    let after_claim = events.events_for(Duration::from_millis(700))?;
    let claim_events: Vec<&Value> = after_claim
        .iter()
        .filter(|e| e["op"] == "lease.changed")
        .collect();
    assert_eq!(
        claim_events.len(),
        1,
        "claim through daemon must emit exactly one lease.changed event: {after_claim:?}"
    );
    assert_eq!(claim_events[0]["action"], "claimed");
    assert!(claim_events[0].get("source").is_none());

    client.send(&rpc(
        &fx.kb,
        Some("worker-1"),
        Request::QueueRelease(QueueReleaseRequest {
            kb: Some("kb".into()),
            id: "task-once".into(),
            worker_id: Some("worker-1".into()),
            force: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);

    let after_release = events.events_for(Duration::from_millis(700))?;
    let release_events: Vec<&Value> = after_release
        .iter()
        .filter(|e| e["op"] == "lease.changed")
        .collect();
    assert_eq!(
        release_events.len(),
        1,
        "release through daemon must emit exactly one lease.changed event: {after_release:?}"
    );
    assert_eq!(release_events[0]["action"], "released");
    assert!(release_events[0].get("source").is_none());

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn replay_after_ring_is_exhausted_comes_from_change_log() -> TestResult {
    let fx = start_with_template(InitTemplate::Notes, 60_000)?;
    fx.daemon.set_sse_replay_capacity(2);
    let mut client = Session::open(&fx.sock)?;

    for i in 1..=5 {
        client.send(&rpc(&fx.kb, Some("ochre"), create_note(&format!("e-{i}"))))?;
        assert_eq!(client.recv()?["ok"], true);
    }

    // Ring holds only [4, 5]; seq 2 and 3 must be replayed from `idx_change`, with no resync.
    let mut resumed = Session::open(&fx.sock)?;
    resumed.send(&json!({ "subscribe": { "since_seq": 1 } }))?;
    assert_eq!(resumed.recv()?["op"], "stream.subscribed");

    let mut replayed = Vec::new();
    for _ in 0..4 {
        replayed.push(resumed.recv_event(|_| true)?);
    }
    let seqs: Vec<u64> = replayed.iter().filter_map(|e| e["seq"].as_u64()).collect();
    let ids: Vec<&str> = replayed.iter().filter_map(|e| e["id"].as_str()).collect();
    assert_eq!(seqs, vec![2, 3, 4, 5], "{replayed:?}");
    assert_eq!(ids, vec!["e-2", "e-3", "e-4", "e-5"], "{replayed:?}");
    assert!(replayed.iter().all(|e| e["op"] == "entry.created"));

    // Foreign cache epoch must still trigger `stream.resync_required`.
    let mut foreign = Session::open(&fx.sock)?;
    foreign.send(&json!({ "subscribe": { "since_seq": "000000000000:1" } }))?;
    assert_eq!(foreign.recv()?["op"], "stream.subscribed");
    let resync = foreign.recv_event(|_| true)?;
    assert_eq!(resync["op"], "stream.resync_required", "{resync}");
    assert_eq!(resync["seq"], 5);
    assert_eq!(resync["oldest_available"], 1);

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn asset_upload_appends_to_change_log_and_shares_seq() -> TestResult {
    let fx = start_with_template(InitTemplate::Notes, 60_000)?;
    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    assert_eq!(events.recv()?["op"], "stream.subscribed");

    let status = http_post_asset(&fx.daemon, "diagram.png", b"\x89PNG\r\n\x1a\n")?;
    assert_eq!(status, 201);

    let ev = events.recv_event(|e| e["op"] == "asset.uploaded")?;
    let live_seq = ev["seq"].as_u64().ok_or("asset seq")?;

    let mut client = Session::open(&fx.sock)?;
    client.send(&rpc(
        &fx.kb,
        None,
        Request::Changes(ChangesRequest::default()),
    ))?;
    let ch = client.recv()?;
    let rows = ch["result"]["changes"].as_array().ok_or("changes")?;
    let found = rows.iter().find(|r| r["op"] == "asset.uploaded");
    assert!(found.is_some(), "asset.uploaded missing from log: {ch}");
    assert_eq!(found.and_then(|r| r["seq"].as_u64()), Some(live_seq));

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn park_on_claimed_item_does_not_emit_spurious_external_watch_release() -> TestResult {
    let fx = start_with_template(InitTemplate::Software, 150)?;
    let mut client = Session::open(&fx.sock)?;
    let mut fields = BTreeMap::new();
    fields.insert("kind".into(), json!("bug"));
    fields.insert("status".into(), json!("accepted"));
    fields.insert("priority".into(), json!("high"));
    client.send(&rpc(
        &fx.kb,
        Some("planner"),
        Request::Create(CreateRequest {
            kb: Some("kb".into()),
            entry_type: "backlog_item".into(),
            id: Some("task-park".into()),
            title: "Task Park".into(),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Body.".into(),
            dry_run: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);
    client.send(&rpc(
        &fx.kb,
        Some("worker-1"),
        Request::QueueClaim(QueueClaimRequest {
            kb: Some("kb".into()),
            id: "task-park".into(),
            worker_id: "worker-1".into(),
            run_id: None,
            ttl_secs: Some(300),
            durable: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);

    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    assert_eq!(events.recv()?["op"], "stream.subscribed");

    client.send(&rpc(
        &fx.kb,
        Some("worker-1"),
        Request::QueuePark(QueueParkRequest {
            kb: Some("kb".into()),
            id: "task-park".into(),
            awaiting: "human review".into(),
            retest_after: None,
            worker_id: Some("worker-1".into()),
            expect_hash: None,
            force: false,
        }),
    ))?;
    assert_eq!(client.recv()?["ok"], true);

    let got = events.events_for(Duration::from_millis(600))?;
    assert!(
        got.iter().any(|e| e["op"] == "entry.patched"),
        "expected entry.patched from park: {got:?}"
    );
    assert!(
        !got.iter()
            .any(|e| e["op"] == "lease.changed" && e["source"] == "external_watch"),
        "daemon-initiated park must not trigger external_watch lease.changed: {got:?}"
    );

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn multifile_external_sync_replay_coalesces_without_duplicating_fs_changed() -> TestResult {
    let fx = start_with_template(InitTemplate::Notes, 150)?;
    let mut live = Session::open(&fx.sock)?;
    live.send(&json!({ "subscribe": {} }))?;
    assert_eq!(live.recv()?["op"], "stream.subscribed");

    std::fs::write(
        fx.kb.join("ext-a.md"),
        "---\nid: ext-a\ntitle: Ext A\ntype: note\n---\nA.\n",
    )?;
    std::fs::write(
        fx.kb.join("ext-b.md"),
        "---\nid: ext-b\ntitle: Ext B\ntype: note\n---\nB.\n",
    )?;
    let _ = live.recv_event(|e| {
        e["op"] == "fs.synced"
            && e["changed_ids"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "ext-b"))
    })?;

    let mut replayed = Session::open(&fx.sock)?;
    replayed.send(&json!({ "subscribe": { "since_seq": 0 } }))?;
    assert_eq!(replayed.recv()?["op"], "stream.subscribed");
    let got = replayed.events_for(Duration::from_millis(300))?;
    assert!(
        !got.iter().any(|e| e["op"] == "fs.changed"),
        "un-evicted ring replay must not duplicate fs.changed alongside fs.synced: {got:?}"
    );
    assert!(
        got.iter().any(|e| e["op"] == "fs.synced"),
        "expected fs.synced on replay: {got:?}"
    );

    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn sse_accepts_epoch_seq_cursor_and_rejects_foreign_epoch() -> TestResult {
    let fx = start_with_template(InitTemplate::Notes, 60_000)?;
    let mut client = Session::open(&fx.sock)?;
    client.send(&rpc(&fx.kb, Some("ochre"), create_note("s-1")))?;
    assert_eq!(client.recv()?["ok"], true);
    client.send(&rpc(
        &fx.kb,
        None,
        Request::Changes(ChangesRequest::default()),
    ))?;
    let next = client.recv()?["result"]["next"]
        .as_str()
        .ok_or("next")?
        .to_owned();
    client.send(&rpc(&fx.kb, Some("ochre"), create_note("s-2")))?;
    assert_eq!(client.recv()?["ok"], true);

    let read_one_sse = |cursor: &str| -> Result<(String, Value), Box<dyn Error>> {
        let host = fx.daemon.http_addr();
        let tok = fx.daemon.token();
        let req = format!(
            "GET /api/v2/events HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nLast-Event-ID: {cursor}\r\n\r\n"
        );
        let mut s = fx.daemon.open_http_pair_stream()?;
        s.write_all(req.as_bytes())?;
        s.flush()?;
        let mut r = BufReader::new(s);
        r.get_ref().set_read_timeout(Some(Duration::from_secs(2)))?;
        let (mut ev_name, mut line) = (String::new(), String::new());
        for _ in 0..40 {
            line.clear();
            if r.read_line(&mut line)? == 0 {
                break;
            }
            let t = line.trim_end_matches(['\r', '\n']);
            if let Some(n) = t.strip_prefix("event: ") {
                ev_name = n.to_owned();
            } else if let Some(d) = t.strip_prefix("data: ") {
                return Ok((ev_name, serde_json::from_str(d)?));
            }
        }
        Err("no SSE frame received".into())
    };

    let (ev_ok, data_ok) = read_one_sse(&next)?;
    assert_eq!(ev_ok, "entry.created");
    assert_eq!(data_ok["id"], "s-2");
    assert_eq!(data_ok["seq"], 2);

    let (ev_bad, data_bad) = read_one_sse("000000000000:1")?;
    assert_eq!(ev_bad, "stream.resync_required");
    assert_eq!(data_bad["seq"], 2);

    fx.daemon.shutdown();
    Ok(())
}
