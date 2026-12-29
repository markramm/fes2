//! A daemon serving an outer KB must only answer requests whose `cwd` resolves to the library
//! it serves — never stealing requests for a nested KB or a missing directory, while still
//! answering requests from ordinary subfolders of the served KB.

#![cfg(unix)]

use crate::common::Fes;
use fes2::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn socket_rpc(sock: &Path, cwd: &Path, request: Value) -> Result<Value, Box<dyn Error>> {
    let mut stream = UnixStream::connect(sock)?;
    let msg = json!({ "cwd": cwd, "request": request });
    writeln!(stream, "{msg}")?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(serde_json::from_str(&line)?)
}

fn fes_from(dir: &Path, cache: &Path) -> Fes {
    Fes::bin(env!("CARGO_BIN_EXE_fes"))
        .cache(cache)
        .current_dir(dir)
}

fn init_notes_kb(dir: &Path, cache: &Path) -> TestResult {
    std::fs::create_dir_all(dir)?;
    let (code, _, err) = Fes::at(dir, cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["init", ".", "--template", "notes"])
        .text();
    assert_eq!(code, 0, "init {}: {err}", dir.display());
    Ok(())
}

fn create_note_args<'a>(target: &'a str, id: &'a str, title: &'a str) -> [&'a str; 11] {
    [
        "-C", target, "create", "-t", "note", "--id", id, "--title", title, "-b", "x",
    ]
}

#[test]
fn nested_kb_create_and_lint_match_with_and_without_outer_daemon() -> TestResult {
    let tmp = TempDir::new()?;
    let here = tmp.path().join("here");
    let inner = here.join("inner");
    let cache = tmp.path().join("cache");
    let sock = tmp.path().join("outer.sock");
    let state_dir = tmp.path().join("state");
    std::fs::create_dir_all(&state_dir)?;

    init_notes_kb(&here, &cache)?;
    init_notes_kb(&inner, &cache)?;

    // Seed three notes in `here` so `here` and `here/inner` have distinct entry counts.
    for id in ["outer-1", "outer-2", "outer-3"] {
        let (code, _, err) = Fes::at(&here, &cache)
            .env("FES2_NO_DAEMON", "1")
            .args(["create", "-t", "note", "--id", id, "--title", id, "-b", "x"])
            .text();
        assert_eq!(code, 0, "seed {id}: {err}");
    }

    let daemon = start_daemon(DaemonConfig {
        cwd: here.clone(),
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock.clone()),
        token_file: Some(state_dir.join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })?;

    // Baseline without daemon: create in `here/inner` and lint `here/inner`.
    let (code, _, err) = fes_from(&here, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(create_note_args("inner", "no-daemon-note", "No Daemon"))
        .text();
    assert_eq!(code, 0, "no-daemon create: {err}");
    let (code, lint_no_daemon, err) = fes_from(&here, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["-C", "inner", "lint", "--summary", "--format", "json"])
        .json();
    assert_eq!(code, 0, "no-daemon lint: {err}");
    assert_eq!(lint_no_daemon["checked_entries"], 1, "{lint_no_daemon}");

    // With explicit FES2_DAEMON_SOCKET (both absolute and relative `-C`): creates land in `inner`.
    let inner_str = inner.to_str().ok_or("utf8 inner path")?;
    for (target, id) in [(inner_str, "with-sock-note"), ("inner", "rel-inner-note")] {
        let (code, _, err) = fes_from(&here, &cache)
            .env_remove("FES2_NO_DAEMON")
            .env("FES2_DAEMON_SOCKET", &sock)
            .args(create_note_args(target, id, id))
            .text();
        assert_eq!(code, 0, "daemon-socket create ({target}): {err}");
        assert!(
            inner.join(format!("notes/{id}.md")).is_file(),
            "entry {id} must be created in inner KB, not outer KB"
        );
        assert!(
            !here.join(format!("notes/{id}.md")).exists(),
            "outer KB must not receive inner KB's entry {id}"
        );
    }

    // Lint with explicit socket and with auto-discovered daemon via FES2_STATE_DIR must check
    // `inner` (3 entries) rather than `here` (3 entries — add one more to `here` so counts differ).
    let (code, _, err) = Fes::at(&here, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args([
            "create", "-t", "note", "--id", "outer-4", "--title", "Outer 4", "-b", "x",
        ])
        .text();
    assert_eq!(code, 0, "{err}");

    for (env_k, env_v, target) in [
        ("FES2_DAEMON_SOCKET", sock.as_os_str(), inner_str),
        ("FES2_STATE_DIR", state_dir.as_os_str(), "inner"),
    ] {
        let (code, lint_out, err) = fes_from(&here, &cache)
            .env_remove("FES2_NO_DAEMON")
            .env(env_k, env_v)
            .args(["-C", target, "lint", "--summary", "--format", "json"])
            .json();
        assert_eq!(code, 0, "lint ({env_k}): {err}");
        assert_eq!(
            lint_out["checked_entries"], 3,
            "lint via {env_k} must check inner KB (3 entries), not outer KB (4): {lint_out}"
        );
    }

    daemon.shutdown();
    Ok(())
}

#[test]
fn missing_cwd_and_nested_subfolder_mismatch_while_ordinary_subfolder_is_served() -> TestResult {
    let tmp = TempDir::new()?;
    let here = tmp.path().join("here");
    let ordinary_sub = here.join("notes/sub");
    let inner = here.join("inner");
    let inner_sub = inner.join("notes/deep");
    let missing = tmp.path().join("does-not-exist");
    let cache = tmp.path().join("cache");
    let sock = tmp.path().join("outer.sock");

    init_notes_kb(&here, &cache)?;
    init_notes_kb(&inner, &cache)?;
    std::fs::create_dir_all(&ordinary_sub)?;
    std::fs::create_dir_all(&inner_sub)?;

    let daemon = start_daemon(DaemonConfig {
        cwd: here.clone(),
        cache_dir: Some(cache),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })?;

    let query_req = json!({ "op": "query", "params": {} });
    let create_req = json!({
        "op": "create",
        "params": {
            "entry_type": "note",
            "id": "should-not-land",
            "title": "Should Not Land",
            "body": "Body."
        }
    });

    // Missing cwd must return library_mismatch and never read or write the served KB.
    let miss_q = socket_rpc(&sock, &missing, query_req.clone())?;
    assert_eq!(miss_q["library_mismatch"], true, "{miss_q}");
    let miss_c = socket_rpc(&sock, &missing, create_req)?;
    assert_eq!(miss_c["library_mismatch"], true, "{miss_c}");
    assert!(!here.join("notes/should-not-land.md").exists());

    // Regular file path as cwd must also mismatch.
    let file_q = socket_rpc(&sock, &here.join("kb.yaml"), query_req.clone())?;
    assert_eq!(file_q["library_mismatch"], true, "{file_q}");

    // Nested KB root and its subfolder must mismatch.
    let inner_q = socket_rpc(&sock, &inner, query_req.clone())?;
    assert_eq!(inner_q["library_mismatch"], true, "{inner_q}");
    let inner_sub_q = socket_rpc(&sock, &inner_sub, query_req.clone())?;
    assert_eq!(inner_sub_q["library_mismatch"], true, "{inner_sub_q}");

    // Ordinary subfolder of the served KB is still answered by the daemon.
    let sub_q = socket_rpc(&sock, &ordinary_sub, query_req)?;
    assert_eq!(sub_q["ok"], true, "{sub_q}");
    let sub_create = socket_rpc(
        &sock,
        &ordinary_sub,
        json!({
            "op": "create",
            "params": {
                "entry_type": "note",
                "id": "from-subfolder",
                "title": "From Subfolder",
                "body": "Body."
            }
        }),
    )?;
    assert_eq!(sub_create["ok"], true, "{sub_create}");
    assert!(here.join("notes/from-subfolder.md").is_file());

    daemon.shutdown();
    Ok(())
}
