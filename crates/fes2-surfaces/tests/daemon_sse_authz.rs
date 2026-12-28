#![cfg(unix)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CommitOutcome, CommitRequest, CreateRequest, InitRequest, InitTemplate, Outcome,
    PatchOp, PatchRequest, Principal, Request,
};
use fes2_surfaces::daemon::{event_for_request, start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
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

fn run_git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").current_dir(dir).args(args).output()?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(())
}

fn post_rpc(daemon: &DaemonHandle, token: &str, req: &Request) -> Result<Value, Box<dyn Error>> {
    let body = serde_json::to_string(req)?;
    let host = daemon.http_addr().to_string();
    let raw = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
        .set_read_timeout(Some(Duration::from_millis(250)))?;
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

fn seed_two_kbs_in_git(root: &Path, cache: &Path) -> TestResult {
    run_git(root, &["init"])?;
    run_git(root, &["config", "user.name", "FeS2 Test"])?;
    run_git(root, &["config", "user.email", "test@fes2.local"])?;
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
        "library = \"sse-authz\"\n[kbs]\npublic = \"public\"\nsecret = \"secret\"\n",
    )?;
    for (kb, id, title) in [
        ("public", "p-1", "Public Claim"),
        ("secret", "s-1", "Secret Claim"),
    ] {
        engine.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "note".into(),
            id: Some(id.into()),
            title: title.into(),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::new(),
            body: "Initial body.".into(),
            dry_run: false,
        }))?;
    }
    run_git(root, &["add", "."])?;
    run_git(root, &["commit", "-m", "initial seed"])?;
    Ok(())
}

fn patch_entry_rpc(
    daemon: &DaemonHandle,
    token: &str,
    kb: &str,
    id: &str,
    summary: &str,
) -> TestResult {
    let resp = post_rpc(
        daemon,
        token,
        &Request::Patch(PatchRequest {
            kb: Some(kb.into()),
            id: id.into(),
            ops: vec![PatchOp::Set {
                field: "summary".into(),
                value: json!(summary),
            }],
            expect_hash: None,
            reason: None,
            ..Default::default()
        }),
    )?;
    assert_eq!(resp["ok"], true, "patch {kb}:{id} failed: {resp}");
    Ok(())
}

fn commit_rpc(
    daemon: &DaemonHandle,
    token: &str,
    kb: Option<&str>,
    ids: &[&str],
    msg: &str,
    expected_kbs: Value,
) -> TestResult {
    let resp = post_rpc(
        daemon,
        token,
        &Request::Commit(CommitRequest {
            kb: kb.map(str::to_owned),
            ids: ids.iter().map(|s| (*s).to_owned()).collect(),
            message: msg.into(),
            dry_run: false,
        }),
    )?;
    assert_eq!(resp["ok"], true, "commit '{msg}' failed: {resp}");
    assert_eq!(resp["result"]["committed_kbs"], expected_kbs);
    Ok(())
}

fn run_secret_and_mixed_commits(daemon: &DaemonHandle, admin_tok: &str) -> TestResult {
    patch_entry_rpc(daemon, admin_tok, "secret", "s-1", "secret edit 1")?;
    commit_rpc(
        daemon,
        admin_tok,
        None,
        &["secret:s-1"],
        "commit secret none kb",
        json!(["secret"]),
    )?;

    patch_entry_rpc(daemon, admin_tok, "secret", "s-1", "secret edit 2")?;
    commit_rpc(
        daemon,
        admin_tok,
        Some("public"),
        &["secret:s-1"],
        "commit secret spoofed public kb",
        json!(["secret"]),
    )?;

    patch_entry_rpc(daemon, admin_tok, "public", "p-1", "public edit 1")?;
    patch_entry_rpc(daemon, admin_tok, "secret", "s-1", "secret edit 3")?;
    commit_rpc(
        daemon,
        admin_tok,
        Some("public"),
        &["public:p-1", "secret:s-1"],
        "commit both kbs",
        json!(["public", "secret"]),
    )
}

#[test]
fn noop_commit_outcome_emits_no_sse_event() {
    let noop_req = Request::Commit(CommitRequest {
        kb: None,
        ids: vec!["secret:s-1".into()],
        message: "noop".into(),
        dry_run: false,
    });
    let noop_out = Outcome::Commit(CommitOutcome {
        library: "l".into(),
        repo_root: "/tmp".into(),
        commit_sha: None,
        committed_paths: Vec::new(),
        committed_kbs: Vec::new(),
        dry_run: false,
    });
    assert!(event_for_request(&noop_req, &noop_out).is_none());
}

#[test]
fn commit_created_sse_authz_and_scoped_fs_synced_block_secret_leaks() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    seed_two_kbs_in_git(tmp.path(), &cache)?;

    let daemon = start_daemon(DaemonConfig {
        cwd: tmp.path().to_path_buf(),
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 80,
        authorizer: Some(Arc::new(PublicReaderAuthorizer)),
    })?;
    let admin_tok = daemon.issue_token("admin")?;
    let reader_tok = daemon.issue_token("reader-agent")?;
    let (_r_stream, mut r_sse) = open_sse(&daemon, &reader_tok, "")?;
    let (_a_stream, mut a_sse) = open_sse(&daemon, &admin_tok, "")?;

    // 1. Secret commit with req.kb = None, spoofed req.kb = Some("public"), and multi-KB commit.
    run_secret_and_mixed_commits(&daemon, &admin_tok)?;

    // 2. External disk edit inside secret triggers fs.synced scoped to secret.
    std::fs::write(
        tmp.path().join("secret/notes/s-disk.md"),
        "---\nid: s-disk\ntitle: Secret Disk\ntype: note\n---\nClassified.\n",
    )?;
    let admin_evts = read_sse_events_until(&mut a_sse, Duration::from_secs(3), |evts| {
        let commits = evts.iter().filter(|(n, _)| n == "commit.created").count();
        let secret_sync = evts
            .iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "secret");
        commits >= 3 && secret_sync
    });
    assert!(
        admin_evts
            .iter()
            .filter(|(n, _)| n == "commit.created")
            .count()
            >= 3
    );
    assert!(admin_evts
        .iter()
        .any(|(n, v)| n == "fs.synced" && v["kb"] == "secret"));

    // 3. Public-only commit followed by external disk edit inside public -> delivered to reader;
    //    ZERO secret leaks across all events. (Write p-disk.md after commit so sync_for_request
    //    doesn't consume it before sync_watch_loop emits fs.synced.)
    patch_entry_rpc(&daemon, &admin_tok, "public", "p-1", "public edit 2")?;
    commit_rpc(
        &daemon,
        &admin_tok,
        None,
        &["public:p-1"],
        "commit public only",
        json!(["public"]),
    )?;
    std::fs::write(
        tmp.path().join("public/notes/p-disk.md"),
        "---\nid: p-disk\ntitle: Public Disk\ntype: note\n---\nVisible.\n",
    )?;

    let reader_evts = read_sse_events_until(&mut r_sse, Duration::from_secs(3), |evts| {
        let has_pub_commit = evts
            .iter()
            .any(|(n, v)| n == "commit.created" && v["committed_kbs"] == json!(["public"]));
        let has_pub_sync = evts
            .iter()
            .any(|(n, v)| n == "fs.synced" && v["kb"] == "public");
        has_pub_commit && has_pub_sync
    });
    assert!(reader_evts
        .iter()
        .any(|(n, v)| n == "commit.created" && v["committed_kbs"] == json!(["public"])));
    assert!(reader_evts
        .iter()
        .any(|(n, v)| n == "fs.synced" && v["kb"] == "public"));
    for (name, val) in &reader_evts {
        let serialized = serde_json::to_string(val)?;
        assert!(
            !serialized.contains("secret"),
            "restricted reader leaked secret data in SSE event '{name}': {serialized}"
        );
    }

    daemon.shutdown();
    Ok(())
}
