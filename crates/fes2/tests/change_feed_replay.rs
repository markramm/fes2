//! Resuming the daemon's event stream: every change-log row the subscriber may read is replayed,
//! whichever process wrote it; a cursor from `changes` is always accepted; and each lease change
//! is announced and logged once.

#![cfg(unix)]

use crate::change_feed_live_seq::{rpc, Session, TestResult};
use fes2::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, ChangesRequest, CreateRequest, InitRequest, InitTemplate, MoveRequest, Principal,
    QueueClaimRequest, QueueParkRequest, Request,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

const QUIET: Duration = Duration::from_millis(400);
/// Longer than the watcher's debounce, so a change it finds has been announced.
const WATCHED: Duration = Duration::from_millis(900);

/// Lets callers over the socket read `kb` but not `other`.
struct KbOnly;

impl Authorizer for KbOnly {
    fn permits(&self, principal: &Principal, kb: &str, _cap: Capability) -> bool {
        principal.actor != "unix-local" || kb == "kb"
    }
}

/// A daemon over two KBs, `kb` and `other`, and an engine that shares its cache the way another
/// FeS2 process does.
struct Library {
    tmp: TempDir,
    daemon: DaemonHandle,
}

impl Library {
    fn start(authorizer: Option<Arc<dyn Authorizer>>) -> Result<Self, Box<dyn Error>> {
        let tmp = TempDir::new()?;
        let root = tmp.path();
        for name in ["kb", "other"] {
            Engine::new(root)
                .with_cache_dir(root.join("cache"))
                .execute(Request::Init(InitRequest {
                    dir: root.join(name),
                    name: Some(name.into()),
                    template: InitTemplate::Software,
                }))?;
        }
        std::fs::write(
            root.join(".fes2-library.toml"),
            "library = \"feed\"\n[kbs]\nkb = \"kb\"\nother = \"other\"\n",
        )?;
        let daemon = start_daemon(DaemonConfig {
            cwd: root.to_path_buf(),
            cache_dir: Some(root.join("cache")),
            bind: "127.0.0.1:0".into(),
            socket: Some(root.join("fes2.sock")),
            token_file: Some(root.join("serve.token")),
            sync_interval_ms: 60_000,
            authorizer,
        })?;
        Ok(Self { tmp, daemon })
    }

    fn sock(&self) -> PathBuf {
        self.tmp.path().join("fes2.sock")
    }

    fn other_process(&self) -> Engine {
        Engine::new(self.tmp.path()).with_cache_dir(self.tmp.path().join("cache"))
    }

    fn ask(&self, request: Request) -> Result<Value, Box<dyn Error>> {
        let mut client = Session::open(&self.sock())?;
        client.send(&rpc(self.tmp.path(), Some("ochre"), request))?;
        let answer = client.recv()?;
        assert_eq!(answer["ok"], true, "{answer}");
        Ok(answer["result"].clone())
    }

    fn next(&self, kb: Option<&str>, since: Option<&str>) -> Result<String, Box<dyn Error>> {
        let answer = self.ask(Request::Changes(ChangesRequest {
            kb: kb.map(str::to_owned),
            since: since.map(str::to_owned),
            ..ChangesRequest::default()
        }))?;
        Ok(answer["next"].as_str().ok_or("next")?.to_owned())
    }

    fn subscribe(&self, params: Value) -> Result<Session, Box<dyn Error>> {
        let mut events = Session::open(&self.sock())?;
        events.send(&json!({ "subscribe": params }))?;
        assert_eq!(events.recv()?["op"], "stream.subscribed");
        Ok(events)
    }

    fn replay(&self, params: Value) -> Result<Vec<Value>, Box<dyn Error>> {
        self.subscribe(params)?.events_for(QUIET)
    }

    fn lease_rows(&self) -> Result<Vec<Value>, Box<dyn Error>> {
        let answer = self.ask(Request::Changes(ChangesRequest::default()))?;
        let rows = answer["changes"].as_array().ok_or("changes")?;
        Ok(rows
            .iter()
            .filter(|r| r["op"] == "lease.changed")
            .cloned()
            .collect())
    }
}

fn create(kb: &str, id: &str) -> Request {
    let fields = [
        ("kind", "bug"),
        ("status", "accepted"),
        ("priority", "high"),
    ];
    Request::Create(CreateRequest {
        kb: Some(kb.into()),
        entry_type: "backlog_item".into(),
        id: Some(id.into()),
        title: id.into(),
        summary: None,
        tags: Vec::new(),
        fields: fields
            .into_iter()
            .map(|(k, v)| (k.to_owned(), json!(v)))
            .collect::<BTreeMap<_, _>>(),
        body: "Body.".into(),
        dry_run: false,
    })
}

fn claim(id: &str, worker: &str) -> Request {
    Request::QueueClaim(QueueClaimRequest {
        kb: Some("kb".into()),
        id: id.into(),
        worker_id: worker.into(),
        run_id: None,
        ttl_secs: Some(300),
        durable: false,
    })
}

fn park(id: &str, worker: &str) -> Request {
    Request::QueuePark(QueueParkRequest {
        kb: Some("kb".into()),
        id: id.into(),
        awaiting: "human review".into(),
        retest_after: None,
        worker_id: Some(worker.into()),
        expect_hash: None,
        force: false,
    })
}

fn seqs(events: &[Value]) -> Vec<u64> {
    events.iter().filter_map(|e| e["seq"].as_u64()).collect()
}

#[test]
fn a_changes_cursor_past_the_subscribed_kb_is_up_to_date() -> TestResult {
    let lib = Library::start(None)?;
    lib.ask(create("kb", "a"))?;
    let filtered = lib.next(Some("kb"), None)?;
    lib.ask(create("other", "b"))?;

    let unfiltered = lib.next(None, None)?;
    let polled_again = lib.next(Some("kb"), Some(&filtered))?;
    for cursor in [&unfiltered, &polled_again] {
        let got = lib.replay(json!({ "kb": "kb", "since_seq": cursor }))?;
        assert!(got.is_empty(), "{cursor}: {got:?}");
    }
    let mut events = lib.subscribe(json!({ "kb": "kb", "since_seq": unfiltered }))?;
    lib.ask(create("kb", "live"))?;
    assert_eq!(seqs(&events.events_for(QUIET)?), [3], "live after resuming");

    // A point past the end of the log is still refused.
    let ahead = lib.replay(json!({ "kb": "kb", "since_seq": 99 }))?;
    assert_eq!(ahead[0]["op"], "stream.resync_required", "{ahead:?}");
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn a_reader_of_one_kb_resumes_past_changes_it_may_not_read() -> TestResult {
    let lib = Library::start(Some(Arc::new(KbOnly)))?;
    lib.other_process().execute(create("kb", "a"))?;
    lib.other_process().execute(create("other", "hidden"))?;

    let first = lib.next(None, None)?;
    let cursor = lib.next(None, Some(&first))?;
    assert!(cursor.ends_with(":2"), "{cursor}");
    let got = lib.replay(json!({ "since_seq": cursor }))?;
    assert!(got.is_empty(), "{got:?}");

    // The numbers it is told cover only the KB it may read.
    let ahead = lib.replay(json!({ "since_seq": 99 }))?;
    assert_eq!(ahead[0]["op"], "stream.resync_required", "{ahead:?}");
    assert_eq!(
        (&ahead[0]["seq"], &ahead[0]["oldest_available"]),
        (&json!(1), &json!(1))
    );
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn replay_includes_rows_another_process_logged() -> TestResult {
    let lib = Library::start(None)?;
    lib.ask(create("kb", "d1"))?;
    lib.other_process().execute(create("kb", "between"))?;
    lib.ask(create("kb", "d2"))?;
    lib.other_process().execute(create("kb", "last"))?;

    let got = lib.replay(json!({ "since_seq": 1 }))?;
    assert_eq!(seqs(&got), vec![2, 3, 4], "{got:?}");
    let ids: Vec<&str> = got.iter().filter_map(|e| e["id"].as_str()).collect();
    assert_eq!(ids, ["between", "d2", "last"]);
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn subscribing_while_others_write_neither_drops_nor_repeats_an_event() -> TestResult {
    const WRITES: u64 = 24;
    let lib = Library::start(None)?;
    lib.ask(create("kb", "first"))?;
    std::thread::scope(|scope| -> TestResult {
        let writer = scope.spawn(|| {
            for i in 0..WRITES {
                lib.ask(create("kb", &format!("w-{i}")))
                    .map_err(|e| e.to_string())?;
            }
            Ok::<(), String>(())
        });
        let mut streams = Vec::new();
        for _ in 0..12 {
            streams.push(lib.subscribe(json!({ "since_seq": 1 }))?);
            std::thread::sleep(Duration::from_millis(5));
        }
        writer.join().map_err(|_| "writer panicked")??;
        for mut events in streams {
            let got = events.events_for(QUIET)?;
            assert_eq!(seqs(&got), (2..=WRITES + 1).collect::<Vec<_>>());
            assert!(
                got.iter().all(|e| e["content_hash"].is_string()),
                "an event the daemon broadcast keeps its full payload: {got:?}"
            );
        }
        Ok(())
    })?;
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn an_outside_edit_replays_from_the_log_as_fs_synced() -> TestResult {
    let lib = Library::start(None)?;
    lib.daemon.set_sse_replay_capacity(1);
    lib.ask(create("kb", "a"))?;
    let path = lib.tmp.path().join("kb/outside.md");
    std::fs::write(&path, "---\nid: outside\ntitle: O\ntype: backlog_item\nkind: bug\nstatus: accepted\npriority: high\n---\nX.\n")?;
    lib.ask(create("kb", "b"))?;
    std::fs::remove_file(&path)?;
    lib.ask(create("kb", "c"))?;

    let got = lib.replay(json!({ "since_seq": 1 }))?;
    let ops: Vec<&str> = got.iter().filter_map(|e| e["op"].as_str()).collect();
    assert_eq!(
        ops,
        ["fs.synced", "entry.created", "fs.synced", "entry.created"],
        "{got:?}"
    );
    assert_eq!(got[0]["changed_ids"], json!(["outside"]));
    assert_eq!(got[0]["changed_paths"], json!(["outside.md"]));
    assert_eq!(got[0]["actor"], "external");
    assert_eq!(got[2]["removed_ids"], json!(["outside"]));
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn parking_a_claimed_item_announces_the_released_lease_once() -> TestResult {
    let lib = Library::start(None)?;
    lib.ask(create("kb", "t1"))?;
    lib.ask(claim("t1", "worker-1"))?;
    let mut events = lib.subscribe(json!({}))?;
    lib.ask(park("t1", "worker-1"))?;

    let got = events.events_for(WATCHED)?;
    let ops: Vec<&str> = got.iter().filter_map(|e| e["op"].as_str()).collect();
    assert_eq!(ops, ["entry.patched", "lease.changed"], "{got:?}");
    let released = &got[1];
    assert_eq!(released["action"], "released");
    assert_eq!(
        (&released["kb"], &released["id"]),
        (&json!("kb"), &json!("t1"))
    );
    assert_eq!(released["worker_id"], "worker-1");
    assert_eq!(released["actor"], "ochre");
    assert!(released["lease"].is_null() && released.get("source").is_none());
    assert_eq!(seqs(&got), vec![3, 4], "each has its own log row");

    // Parking it again changes nothing, so nothing is announced or logged.
    lib.ask(park("t1", "worker-1"))?;
    let got = events.events_for(QUIET)?;
    assert!(got.is_empty(), "{got:?}");
    assert!(lib.next(None, None)?.ends_with(":4"));
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn a_lease_another_process_claims_is_logged_once_and_announced() -> TestResult {
    let lib = Library::start(None)?;
    lib.ask(create("kb", "t1"))?;
    lib.ask(create("kb", "t2"))?;
    let mut events = lib.subscribe(json!({}))?;

    lib.other_process().execute(claim("t1", "outsider"))?;
    let got = events.events_for(WATCHED)?;
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["source"], "external_watch");
    let rows = lib.lease_rows()?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        got[0]["seq"], rows[0]["seq"],
        "the event has that row's seq"
    );

    // The same when a write through the daemon comes before the watcher notices.
    lib.other_process().execute(claim("t2", "outsider"))?;
    lib.ask(create("kb", "t3"))?;
    let got = events.events_for(WATCHED)?;
    let ops: Vec<&str> = got.iter().filter_map(|e| e["op"].as_str()).collect();
    assert_eq!(ops, ["lease.changed", "entry.created"], "{got:?}");
    assert_eq!(lib.lease_rows()?.len(), 2);
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn links_a_move_rewrites_in_another_kb_are_replayed() -> TestResult {
    let lib = Library::start(None)?;
    // With no `id` of its own, the entry is named by its path, so moving it breaks links to it.
    std::fs::create_dir_all(lib.tmp.path().join("kb/backlog"))?;
    std::fs::write(
        lib.tmp.path().join("kb/backlog/target.md"),
        "---\ntype: backlog_item\ntitle: T\nkind: bug\nstatus: accepted\npriority: high\n---\nX.\n",
    )?;
    let Request::Create(mut referrer) = create("other", "ref") else {
        return Err("expected a create request".into());
    };
    referrer.body = "See [[kb:backlog/target]].".into();
    lib.ask(Request::Create(referrer))?;
    let moved = lib.ask(Request::Move(MoveRequest {
        kb: Some("kb".into()),
        id: "backlog/target".into(),
        new_rel_path: "backlog/moved.md".into(),
        force: true,
        ..MoveRequest::default()
    }))?;
    assert_eq!(moved["link_rewrites"][0]["kb"], "other", "{moved}");

    for params in [
        json!({ "since_seq": 2, "kb": "other" }),
        json!({ "since_seq": 2 }),
    ] {
        let got = lib.replay(params)?;
        let last = got.last().ok_or("nothing replayed")?;
        assert_eq!(
            (&last["op"], &last["kb"], &last["id"], &last["seq"]),
            (
                &json!("entry.patched"),
                &json!("other"),
                &json!("ref"),
                &json!(4)
            ),
            "{got:?}"
        );
    }
    let got = lib.replay(json!({ "since_seq": 2 }))?;
    assert_eq!(
        (got.len(), &got[0]["op"], &got[0]["seq"]),
        (2, &json!("entry.moved"), &json!(3))
    );
    lib.daemon.shutdown();
    Ok(())
}

#[test]
fn leases_other_processes_claim_are_announced_in_log_order_and_not_twice() -> TestResult {
    let lib = Library::start(None)?;
    for id in ["aa", "mm", "zz"] {
        lib.ask(create("kb", id))?;
    }
    let mut connected = lib.subscribe(json!({}))?;
    for id in ["zz", "mm", "aa"] {
        lib.other_process().execute(claim(id, "outsider"))?;
    }
    // Resumes before the watcher has announced the claims.
    let mut resumed = lib.subscribe(json!({ "since_seq": 3 }))?;
    for (name, stream) in [("connected", &mut connected), ("resumed", &mut resumed)] {
        let got = stream.events_for(WATCHED)?;
        assert_eq!(got.len(), 3, "{name}: {got:?}");
        assert_eq!(seqs(&got), [4, 5, 6], "{name}: {got:?}");
    }
    lib.daemon.shutdown();
    Ok(())
}
