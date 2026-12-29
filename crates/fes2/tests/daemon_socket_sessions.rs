//! The daemon's Unix socket as a long-lived session: several requests on one connection, request
//! ids echoed back, and a subscription that streams the same events as `GET /api/v2/events`.
#![cfg(unix)]

use fes2::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_engine::Engine;
use fes2_model::{InitRequest, InitTemplate, Request};
use serde_json::{json, Value};
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

struct Fixture {
    _tmp: TempDir,
    kb: PathBuf,
    sock: PathBuf,
    daemon: DaemonHandle,
}

fn start(sync_interval_ms: u64) -> Result<Fixture, Box<dyn Error>> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    Engine::new(&kb)
        .with_cache_dir(&cache)
        .execute(Request::Init(InitRequest {
            dir: kb.clone(),
            name: Some("notes".into()),
            template: InitTemplate::Notes,
        }))?;
    let sock = tmp.path().join("d.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: kb.clone(),
        cache_dir: Some(cache),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock.clone()),
        token_file: Some(tmp.path().join("serve.token")),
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

struct Session {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Session {
    fn open(sock: &Path) -> Result<Self, Box<dyn Error>> {
        let stream = UnixStream::connect(sock)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        Ok(Self {
            writer: stream.try_clone()?,
            reader: BufReader::new(stream),
        })
    }

    fn send(&mut self, line: &Value) -> TestResult {
        writeln!(self.writer, "{line}")?;
        self.writer.flush()?;
        Ok(())
    }

    fn recv(&mut self) -> Result<Value, Box<dyn Error>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err("connection closed".into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    /// Reads event lines until one satisfies `want`, skipping keepalive pings.
    fn recv_event(&mut self, want: impl Fn(&Value) -> bool) -> Result<Value, Box<dyn Error>> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let event = self.recv()?;
            if want(&event) {
                return Ok(event);
            }
        }
        Err("no matching event within 5s".into())
    }

    /// Every event that arrives within `window`.
    fn events_for(&mut self, window: Duration) -> Result<Vec<Value>, Box<dyn Error>> {
        let deadline = Instant::now() + window;
        let mut seen = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            self.reader
                .get_ref()
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => seen.push(serde_json::from_str(&line)?),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    break
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(seen)
    }
}

fn rpc(kb: &Path, id: Option<Value>, actor: Option<&str>, request: Value) -> Value {
    let mut line = json!({ "cwd": kb, "request": request });
    if let Some(id) = id {
        line["id"] = id;
    }
    if let Some(actor) = actor {
        line["principal"] = json!({ "actor": actor, "auth_mode": "local" });
    }
    line
}

fn create(id: &str) -> Value {
    json!({ "op": "create", "params": { "id": id, "title": id, "body": "Body." } })
}

#[test]
fn one_connection_answers_many_requests_and_echoes_ids() -> TestResult {
    let fx = start(200)?;
    let mut s = Session::open(&fx.sock)?;

    s.send(&rpc(
        &fx.kb,
        Some(json!(1)),
        None,
        json!({ "op": "health" }),
    ))?;
    let first = s.recv()?;
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["id"], 1);

    s.send(&rpc(&fx.kb, Some(json!("two")), None, create("n-1")))?;
    let second = s.recv()?;
    assert_eq!(second["ok"], true, "{second}");
    assert_eq!(second["id"], "two");

    s.send(&rpc(&fx.kb, None, None, json!({ "op": "health" })))?;
    let third = s.recv()?;
    assert_eq!(third["ok"], true, "{third}");
    assert!(
        third.get("id").is_none(),
        "no id sent, none echoed: {third}"
    );

    s.send(&rpc(
        &fx.kb,
        Some(json!(4)),
        None,
        json!({ "op": "no_such_op" }),
    ))?;
    let fourth = s.recv()?;
    assert_eq!(fourth["ok"], false, "{fourth}");
    assert_eq!(
        fourth["id"], 4,
        "a request that fails to parse keeps its id: {fourth}"
    );
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn pipelined_requests_are_answered_in_order() -> TestResult {
    let fx = start(200)?;
    let mut s = Session::open(&fx.sock)?;
    let batch: String = (1..=3)
        .map(|n| {
            format!(
                "{}\n",
                rpc(&fx.kb, Some(json!(n)), None, create(&format!("p-{n}")))
            )
        })
        .collect();
    s.writer.write_all(batch.as_bytes())?;
    s.writer.flush()?;
    for n in 1..=3 {
        let resp = s.recv()?;
        assert_eq!(resp["id"], n, "{resp}");
        assert_eq!(resp["ok"], true, "{resp}");
    }
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn a_subscription_streams_writes_with_the_writers_name() -> TestResult {
    let fx = start(200)?;
    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    let ready = events.recv()?;
    assert_eq!(ready["op"], "stream.subscribed", "{ready}");

    let mut writer = Session::open(&fx.sock)?;
    writer.send(&rpc(&fx.kb, None, Some("ochre"), create("from-app")))?;
    assert_eq!(writer.recv()?["ok"], true);

    let created = events.recv_event(|e| e["op"] == "entry.created")?;
    assert_eq!(created["id"], "from-app", "{created}");
    assert_eq!(created["actor"], "ochre", "{created}");
    assert!(created["seq"].as_u64().is_some_and(|s| s > 0), "{created}");

    // The watcher also sees the file the daemon wrote; it must not report it as an outside edit.
    let later = events.events_for(Duration::from_millis(1500))?;
    assert!(
        !later.iter().any(|e| e["actor"] == "external"
            && e["changed_ids"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == "from-app"))),
        "a write through the API was labelled external: {later:?}"
    );
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn a_subscription_resumes_after_a_sequence_number() -> TestResult {
    let fx = start(200)?;
    let mut writer = Session::open(&fx.sock)?;
    for id in ["r-1", "r-2"] {
        writer.send(&rpc(&fx.kb, None, None, create(id)))?;
        assert_eq!(writer.recv()?["ok"], true);
    }

    let mut first = Session::open(&fx.sock)?;
    first.send(&json!({ "subscribe": { "since_seq": 0 } }))?;
    first.recv()?;
    let r1 = first.recv_event(|e| e["op"] == "entry.created" && e["id"] == "r-1")?;
    let seq = r1["seq"].as_u64().ok_or("seq")?;

    let mut resumed = Session::open(&fx.sock)?;
    resumed.send(&json!({ "subscribe": { "since_seq": seq } }))?;
    resumed.recv()?;
    let next = resumed.recv_event(|e| e["op"] == "entry.created")?;
    assert_eq!(next["id"], "r-2", "replay starts after since_seq: {next}");
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn edits_made_outside_fes2_are_labelled_external() -> TestResult {
    let fx = start(60_000)?;
    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    events.recv()?;

    std::fs::write(
        fx.kb.join("by-hand.md"),
        "---\nid: by-hand\ntitle: By Hand\ntype: note\n---\nTyped in vim.\n",
    )?;
    let synced = events.recv_event(|e| e["op"] == "fs.synced")?;
    assert_eq!(synced["actor"], "external", "{synced}");
    assert!(
        synced["changed_ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == "by-hand")),
        "{synced}"
    );
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn an_outside_edit_is_reported_even_when_an_api_write_syncs_it_first() -> TestResult {
    let fx = start(60_000)?;
    let mut events = Session::open(&fx.sock)?;
    events.send(&json!({ "subscribe": {} }))?;
    events.recv()?;

    // The write's own sync picks up the hand edit before the watcher's debounce runs out.
    std::fs::write(
        fx.kb.join("by-hand.md"),
        "---\nid: by-hand\ntitle: By Hand\ntype: note\n---\nTyped in vim.\n",
    )?;
    let mut writer = Session::open(&fx.sock)?;
    writer.send(&rpc(&fx.kb, None, Some("ochre"), create("from-app")))?;
    assert_eq!(writer.recv()?["ok"], true);

    let seen = events.events_for(Duration::from_millis(2000))?;
    let external = seen.iter().position(|e| {
        e["op"] == "fs.synced"
            && e["actor"] == "external"
            && e["changed_ids"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|id| id == "by-hand"))
    });
    let created = seen
        .iter()
        .position(|e| e["op"] == "entry.created" && e["id"] == "from-app");
    assert!(
        external.is_some(),
        "the hand edit was never reported: {seen:?}"
    );
    assert!(created.is_some(), "{seen:?}");
    fx.daemon.shutdown();
    Ok(())
}

#[test]
fn a_malformed_subscription_is_refused_and_the_connection_stays_usable() -> TestResult {
    let fx = start(200)?;
    let mut s = Session::open(&fx.sock)?;
    s.send(&json!({ "subscribe": { "since_seq": "soon" } }))?;
    let refused = s.recv()?;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(refused["error"]["code"], "INVALID_ARGUMENT", "{refused}");

    s.send(&rpc(
        &fx.kb,
        Some(json!(7)),
        None,
        json!({ "op": "health" }),
    ))?;
    assert_eq!(s.recv()?["id"], 7);
    fx.daemon.shutdown();
    Ok(())
}
