#![allow(clippy::unwrap_used)]

use crate::common;

use common::TestCache;
#[cfg(unix)]
use fes2_model::Principal;
use fes2_model::{MetaKind, MetaRecord};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonHandle};
#[cfg(unix)]
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

fn run_fes(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> (i32, String, String) {
    let mut cmd = cache.fes_command(env!("CARGO_BIN_EXE_fes"), cwd);
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_data {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_fes_json(cache: &TestCache, cwd: &Path, args: &[&str], stdin_data: Option<&str>) -> Value {
    let (code, stdout, stderr) = run_fes(cache, cwd, args, stdin_data);
    assert_eq!(code, 0, "args={args:?} stderr={stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn run_git(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[cfg(unix)]
fn post_http_rpc(daemon: &DaemonHandle, body: &Value) -> Value {
    let payload = body.to_string();
    let host = daemon.http_addr();
    let tok = daemon.token();
    let raw = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let mut s = daemon.open_http_pair_stream().unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(raw.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut buf = String::new();
    s.read_to_string(&mut buf).unwrap();
    let (_, resp_body) = buf.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(resp_body).unwrap()
}

fn assert_fes_err(
    cache: &TestCache,
    cwd: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
    expected_exit: i32,
    expected_code: &str,
) {
    let (code, _, stderr) = run_fes(cache, cwd, args, stdin_data);
    assert_eq!(code, expected_exit, "args={args:?} stderr={stderr}");
    assert_eq!(
        serde_json::from_str::<Value>(&stderr).unwrap()["error"]["code"],
        expected_code
    );
}

fn assert_cli_destructive_rejections(cache: &TestCache, kb_dir: &Path) {
    assert_fes_err(
        cache,
        kb_dir,
        &["--json", "patch", "n-1", "--replace-body", "-"],
        Some("New body.\n"),
        2,
        "INVALID_ARGUMENT",
    );
    assert_fes_err(
        cache,
        kb_dir,
        &[
            "--json",
            "patch",
            "n-1",
            "--replace-section",
            "Intro",
            "--content",
            "Revised.",
        ],
        None,
        2,
        "INVALID_ARGUMENT",
    );
    assert_fes_err(
        cache,
        kb_dir,
        &["--json", "move", "n-1", "archive/n-1.md"],
        None,
        2,
        "INVALID_ARGUMENT",
    );
    assert_fes_err(
        cache,
        kb_dir,
        &["--json", "delete", "n-1"],
        None,
        2,
        "INVALID_ARGUMENT",
    );
    assert_fes_err(
        cache,
        kb_dir,
        &[
            "--json",
            "move",
            "n-1",
            "archive/n-1.md",
            "--expect-hash",
            "blake3:wrong",
        ],
        None,
        1,
        "CONFLICT",
    );
}

#[test]
fn cli_destructive_verbs_require_expect_hash_or_force() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("kb");
    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "cas-cli",
        ],
        None,
    );
    let created = run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "create",
            "--id",
            "n-1",
            "--title",
            "Note One",
            "--body",
            "## Intro\n\nOriginal.\n",
        ],
        None,
    );
    let h1 = created["content_hash"].as_str().unwrap().to_owned();

    assert_cli_destructive_rejections(&cache, &kb_dir);

    let p1 = run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "patch",
            "n-1",
            "--expect-hash",
            &h1,
            "--replace-section",
            "Intro",
            "--content",
            "Guarded.",
        ],
        None,
    );
    let h2 = p1["content_hash"].as_str().unwrap().to_owned();
    let p2 = run_fes_json(
        &cache,
        &kb_dir,
        &["--json", "patch", "n-1", "--force", "--replace-body", "-"],
        Some("\n## Intro\n\nForced body.\n"),
    );
    let h3 = p2["content_hash"].as_str().unwrap().to_owned();
    assert_ne!(h3, h2);
    let mv = run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "move",
            "n-1",
            "archive/n-1.md",
            "--expect-hash",
            &h3,
        ],
        None,
    );
    assert_eq!(mv["path"], "archive/n-1.md");
    let del = run_fes_json(
        &cache,
        &kb_dir,
        &["--json", "delete", "n-1", "--force"],
        None,
    );
    assert_eq!(del["changed"], true);
}

#[cfg(unix)]
fn assert_mcp_destructive_cas(cache: &TestCache, kb_dir: &Path, h1: &str) -> String {
    let mut sess = cache.engine(kb_dir).open_session().unwrap();
    let principal = Principal::local_default();
    let mcp_call = |sess: &mut fes2_engine::EngineSession, name: &str, args: Value| -> Value {
        let req = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}).to_string();
        handle_mcp_message(sess, kb_dir, &principal, &req)
            .response
            .unwrap()
    };

    for (tool, args) in [
        (
            "kb_patch",
            json!({"id": "r-1", "ops": [{"op": "replace_body", "content": "X"}]}),
        ),
        (
            "kb_patch",
            json!({"id": "r-1", "ops": [{"op": "replace_section", "heading": "Sec", "content": "X"}]}),
        ),
        (
            "kb_move",
            json!({"id": "r-1", "new_rel_path": "archive/r-1.md"}),
        ),
        ("kb_delete", json!({"id": "r-1"})),
    ] {
        let resp = mcp_call(&mut sess, tool, args);
        assert_eq!(
            resp["result"]["isError"], true,
            "MCP {tool} should reject missing expect_hash"
        );
        let err_txt = resp["result"]["content"][0]["text"].as_str().unwrap();
        let err: Value = serde_json::from_str(err_txt).unwrap();
        assert_eq!(err["code"], "INVALID_ARGUMENT");
    }

    let ok_sec = mcp_call(
        &mut sess,
        "kb_patch",
        json!({"id": "r-1", "expect_hash": h1, "ops": [{"op": "replace_section", "heading": "Sec", "content": "MCP updated."}]}),
    );
    assert_eq!(ok_sec["result"]["isError"], false);
    ok_sec["result"]["structuredContent"]["content_hash"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[cfg(unix)]
fn assert_http_destructive_cas(cache: &TestCache, kb_dir: &Path, h2: &str) {
    let daemon = start_daemon(cache.daemon_config(kb_dir, None, None)).unwrap();
    for bad_req in [
        json!({"op": "patch", "params": {"id": "r-1", "ops": [{"ReplaceBody": {"content": "X"}}]}}),
        json!({"op": "patch", "params": {"id": "r-1", "force": true, "ops": [{"ReplaceBody": {"content": "X"}}]}}),
        json!({"op": "patch", "params": {"id": "r-1", "ops": [{"ReplaceSection": {"heading": "Sec", "content": "X"}}]}}),
        json!({"op": "move", "params": {"id": "r-1", "new_rel_path": "archive/r-1.md"}}),
        json!({"op": "move", "params": {"id": "r-1", "new_rel_path": "archive/r-1.md", "force": true}}),
        json!({"op": "delete", "params": {"id": "r-1"}}),
        json!({"op": "delete", "params": {"id": "r-1", "force": true}}),
    ] {
        let env = post_http_rpc(&daemon, &bad_req);
        assert_eq!(env["ok"], false, "HTTP should reject: {bad_req}");
        assert_eq!(env["error"]["code"], "INVALID_ARGUMENT");
    }

    let rb = post_http_rpc(
        &daemon,
        &json!({"op": "patch", "params": {"id": "r-1", "expect_hash": h2, "ops": [{"ReplaceBody": {"content": "\n## Sec\n\nHTTP body.\n"}}]}}),
    );
    assert_eq!(rb["ok"], true, "rb={rb}");
    let h3 = rb["result"]["content_hash"].as_str().unwrap().to_owned();

    let mv = post_http_rpc(
        &daemon,
        &json!({"op": "move", "params": {"id": "r-1", "new_rel_path": "archive/r-1.md", "expect_hash": h3}}),
    );
    assert_eq!(mv["ok"], true, "mv={mv}");
    let h4 = mv["result"]["content_hash"].as_str().unwrap().to_owned();

    let del = post_http_rpc(
        &daemon,
        &json!({"op": "delete", "params": {"id": "r-1", "expect_hash": h4}}),
    );
    assert_eq!(del["ok"], true, "del={del}");
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn mcp_and_http_reject_destructive_verbs_without_expect_hash_and_forbid_force() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let kb_dir = tmp.path().join("kb");
    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "remote-cas",
        ],
        None,
    );
    let created = run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "create",
            "--id",
            "r-1",
            "--title",
            "Remote",
            "--body",
            "## Sec\n\nInitial.\n",
        ],
        None,
    );
    let h1 = created["content_hash"].as_str().unwrap().to_owned();
    let h2 = assert_mcp_destructive_cas(&cache, &kb_dir, &h1);
    assert_http_destructive_cas(&cache, &kb_dir, &h2);
}

#[test]
fn delete_pending_journal_recovers_after_simulated_mid_delete_crash() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();

    run_fes_json(
        &cache,
        &repo,
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "recover",
        ],
        None,
    );
    let created = run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "create",
            "--id",
            "victim-1",
            "--title",
            "Victim",
            "--body",
            "Original.",
        ],
        None,
    );
    let hash = created["content_hash"].as_str().unwrap().to_owned();

    run_git(&repo, &["init"]);
    run_git(&repo, &["config", "user.name", "FeS2 Test"]);
    run_git(&repo, &["config", "user.email", "test@fes2.local"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "seed"]);

    // Simulate crash right AFTER unlinking markdown file and BEFORE writing tombstone meta
    let pending_dir = kb_dir.join(".kb").join(".pending-delete");
    std::fs::create_dir_all(&pending_dir).unwrap();
    std::fs::write(pending_dir.join(".gitignore"), "*\n").unwrap();
    let mut tombstone = MetaRecord::simple(
        "m-crash-1".into(),
        chrono::Utc::now(),
        "tester".into(),
        MetaKind::WorkLog,
        "Deleted entry 'victim-1' (was 'notes/victim-1.md')".into(),
    );
    tombstone.verdict = Some("deleted".into());
    tombstone.data.insert("event".into(), json!("deleted"));
    tombstone.data.insert("tombstone".into(), json!(true));
    tombstone.data.insert("deleted_hash".into(), json!(hash));
    let journal = json!({
        "id": "victim-1",
        "rel_path": "notes/victim-1.md",
        "purge_meta": false,
        "tombstone": tombstone,
    });
    let journal_path = pending_dir.join("victim-1.json");
    std::fs::write(&journal_path, serde_json::to_vec(&journal).unwrap()).unwrap();
    std::fs::remove_file(kb_dir.join("notes/victim-1.md")).unwrap();

    // git status MUST NOT show any .pending-delete or .tmp files
    let status = run_git(&repo, &["status", "--porcelain"]);
    assert!(
        !status.contains(".pending-delete"),
        "status leaked journal: {status}"
    );
    assert!(!status.contains(".tmp"), "status leaked tmp: {status}");

    // Next command reconciles pending delete: appends tombstone and clears journal
    let q = run_fes_json(&cache, &kb_dir, &["--json", "query"], None);
    assert_eq!(q["total"], 0);
    assert!(!journal_path.exists());
    let meta_path = kb_dir.join(".kb/meta/victim-1.jsonl");
    assert!(meta_path.is_file());
    let meta_raw = std::fs::read_to_string(&meta_path).unwrap();
    let meta_lines: Vec<&str> = meta_raw.lines().collect();
    assert_eq!(meta_lines.len(), 1);
    assert!(meta_lines[0].contains("\"tombstone\":true"));

    // Repeating sync never duplicates the tombstone
    run_fes_json(&cache, &kb_dir, &["--json", "sync"], None);
    let after_sync = std::fs::read_to_string(&meta_path).unwrap();
    assert_eq!(after_sync.lines().count(), 1);
}

#[test]
fn atomic_write_repairs_zero_byte_tmp_gitignore_keeping_git_status_clean() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    // Create a pre-existing KB without root .gitignore entries
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: legacy-git\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    run_git(&repo, &["init"]);
    run_git(&repo, &["config", "user.name", "FeS2 Test"]);
    run_git(&repo, &["config", "user.email", "test@fes2.local"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-m", "initial"]);

    // Plant a 0-byte .kb/.tmp/.gitignore (simulating crash right after open(O_CREAT))
    let tmp_dir = kb_dir.join(".kb").join(".tmp");
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let ignore_path = tmp_dir.join(".gitignore");
    std::fs::write(&ignore_path, b"").unwrap();
    std::fs::write(tmp_dir.join(".fes2-tmp-stale"), b"leftover").unwrap();

    // Perform an atomic write (fes create); it must repair .kb/.tmp/.gitignore to "*\n"
    run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json",
            "create",
            "--id",
            "repaired-1",
            "--title",
            "Repaired",
            "--body",
            "Clean git.",
        ],
        None,
    );
    assert_eq!(std::fs::read(&ignore_path).unwrap(), b"*\n");
    let status = run_git(&repo, &["status", "--porcelain"]);
    assert!(
        !status.contains(".tmp") && !status.contains(".gitignore"),
        "git status leaked .kb/.tmp artifacts: {status}"
    );
}
