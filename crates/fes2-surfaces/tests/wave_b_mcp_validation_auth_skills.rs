#![allow(clippy::unwrap_used)]
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use crate::common;

use common::isolated_command;
use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, InitRequest, InitTemplate, Principal, Request, MCP_STATIC_TOOL_COUNT,
};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_kb(root: &Path) -> (PathBuf, PathBuf) {
    let kb_dir = root.join("proj");
    let cache_dir = root.join("cache");
    Engine::new(root)
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("proj".into()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    git(&kb_dir, &["init"]);
    git(&kb_dir, &["config", "user.name", "FeS2 Test"]);
    git(&kb_dir, &["config", "user.email", "test@example.com"]);
    git(&kb_dir, &["add", "kb.yaml"]);
    git(&kb_dir, &["commit", "-m", "initial kb.yaml"]);
    (kb_dir, cache_dir)
}

fn call_mcp(
    sess: &mut fes2_engine::EngineSession,
    cwd: &Path,
    principal: &Principal,
    id: usize,
    name: &str,
    args: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": args }
    })
    .to_string();
    handle_mcp_message(sess, cwd, principal, &req)
        .response
        .unwrap()
}

fn expect_mcp_ok(resp: &Value) -> &Value {
    assert_eq!(resp["result"]["isError"], false, "expected ok MCP: {resp}");
    &resp["result"]["structuredContent"]
}

fn expect_mcp_err(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], true, "expected err MCP: {resp}");
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

#[test]
fn mcp_enforces_strict_per_action_validation() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_git_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("val-agent");

    let _ = expect_mcp_ok(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        1,
        "kb_create",
        json!({
            "entry_type": "backlog_item",
            "id": "task-val",
            "title": "Validation Task",
            "fields": {"kind": "feature", "status": "accepted"},
            "body": "Body."
        }),
    ));

    let bad_calls = [
        ("queue_inspect", json!({"action": "board", "undated": true})),
        ("queue_inspect", json!({"action": "ready", "lane": "open"})),
        (
            "queue_inspect",
            json!({"action": "check_ready", "id": "task-val", "limit": 5}),
        ),
        (
            "queue_inspect",
            json!({"action": "asks", "since": "2026-01-01"}),
        ),
        ("queue_inspect", json!({"action": "pulse", "for": "alice"})),
        (
            "queue_act",
            json!({"action": "claim", "id": "task-val", "worker_id": "w1", "verdict": "approved"}),
        ),
        (
            "queue_act",
            json!({"action": "commit", "ids": ["task-val"], "message": "m", "worker_id": "w1"}),
        ),
        (
            "queue_act",
            json!({"action": "sync", "message": "unexpected"}),
        ),
        (
            "queue_act",
            json!({"action": "park", "id": "task-val", "awaiting": "ops", "to_status": "done"}),
        ),
        (
            "queue_act",
            json!({"action": "pull_next", "id": "task-val"}),
        ),
        (
            "kb_orient",
            json!({"schema_only": true, "claim_worker": "w1"}),
        ),
        (
            "kb_meta_list",
            json!({"id": "task-val", "stale_diff": true, "kind": "comment"}),
        ),
        (
            "kb_meta_list",
            json!({"id": "task-val", "record_id": "m-1"}),
        ),
        (
            "kb_meta_append",
            json!({"id": "task-val", "challenge_id": "m-1", "source_tier": "1A", "note": "x"}),
        ),
        (
            "kb_meta_append",
            json!({"id": "task-val", "kind": "verification", "source_tier": "1A", "data": {"source_tier": "2"}, "source_ref": "ext", "note": "x"}),
        ),
    ];

    for (idx, (tool, args)) in bad_calls.into_iter().enumerate() {
        let resp = call_mcp(&mut sess, &kb_dir, &principal, 100 + idx, tool, args);
        let err = expect_mcp_err(&resp);
        assert_eq!(
            err["code"], "INVALID_ARGUMENT",
            "case {idx} ({tool}) expected INVALID_ARGUMENT: {err}"
        );
        if idx < 14 {
            assert!(
                err["did_you_mean"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty()),
                "case {idx} ({tool}) expected did_you_mean hints: {err}"
            );
        }
    }
}

#[test]
fn mcp_accepts_review_verdict_aliases() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_git_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("val-agent");

    let _ = expect_mcp_ok(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        1,
        "kb_create",
        json!({
            "entry_type": "backlog_item",
            "id": "task-val",
            "title": "Validation Task",
            "fields": {"kind": "feature", "status": "accepted"},
            "body": "Body."
        }),
    ));
    let _ = expect_mcp_ok(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        200,
        "queue_act",
        json!({"action": "claim", "id": "task-val", "worker_id": "w1"}),
    ));
    let _ = expect_mcp_ok(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        201,
        "queue_act",
        json!({"action": "submit", "id": "task-val", "worker_id": "w1", "note": "ready"}),
    ));
    let req_chg = call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        202,
        "queue_act",
        json!({"action": "review", "id": "task-val", "verdict": "request_changes", "reviewer": "rev", "reason": "add tests"}),
    );
    assert_eq!(expect_mcp_ok(&req_chg)["verdict"], "changes_requested");

    let _ = expect_mcp_ok(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        203,
        "queue_act",
        json!({"action": "submit", "id": "task-val", "worker_id": "w1", "note": "added tests"}),
    ));
    let app = call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        204,
        "queue_act",
        json!({"action": "review", "id": "task-val", "verdict": "approve", "reviewer": "rev"}),
    );
    assert_eq!(expect_mcp_ok(&app)["verdict"], "approved");
}

struct ReaderOnlyAuthorizer;

impl Authorizer for ReaderOnlyAuthorizer {
    fn permits(&self, principal: &Principal, _kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "admin" => true,
            "reader" => matches!(cap, Capability::Read),
            _ => false,
        }
    }
}

#[cfg(unix)]
fn post_http_json(daemon: &DaemonHandle, path: &str, token: &str, body: &Value) -> Value {
    let mut stream = daemon.open_http_pair_stream().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let payload = body.to_string();
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        daemon.http_addr(),
        payload.len()
    );
    stream.write_all(raw.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let (_, body_str) = buf.split_once("\r\n\r\n").unwrap();
    serde_json::from_str(body_str).unwrap()
}

#[cfg(unix)]
fn post_mcp_http(daemon: &DaemonHandle, token: &str, body: &Value) -> Value {
    post_http_json(daemon, "/mcp", token, body)
}

#[cfg(unix)]
#[test]
fn http_mcp_keeps_15_tools_and_enforces_auth_boundaries_on_commit_sync_and_feedback() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_git_kb(tmp.path());
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(cache_dir),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: Some(Arc::new(ReaderOnlyAuthorizer)),
    })
    .unwrap();
    let reader_tok = daemon.issue_token("reader").unwrap();
    let admin_tok = daemon.issue_token("admin").unwrap();

    // tools/list remains strictly 15 tools over HTTP token auth
    let list_val = post_mcp_http(
        &daemon,
        &reader_tok,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
    );
    assert_eq!(
        list_val["result"]["tools"].as_array().unwrap().len(),
        MCP_STATIC_TOOL_COUNT
    );

    // kb_feedback denied over HTTP token auth even for admin actor
    let fb_val = post_mcp_http(
        &daemon,
        &admin_tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "kb_feedback", "arguments": {"slug": "test", "friction": "blocked"}}
        }),
    );
    assert_eq!(expect_mcp_err(&fb_val)["code"], "PERMISSION_DENIED");

    // Admin creates entry; reader cannot commit (Capability::Admin required), admin can
    let _ = expect_mcp_ok(&post_mcp_http(
        &daemon,
        &admin_tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "kb_create", "arguments": {"id": "http-1", "title": "HTTP Entry", "body": "Text."}}
        }),
    ));
    let reader_commit = post_mcp_http(
        &daemon,
        &reader_tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "queue_act", "arguments": {"action": "commit", "ids": ["http-1"], "message": "denied"}}
        }),
    );
    assert_eq!(expect_mcp_err(&reader_commit)["code"], "PERMISSION_DENIED");

    let reader_sync = post_mcp_http(
        &daemon,
        &reader_tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {"name": "queue_act", "arguments": {"action": "sync", "kb": "proj"}}
        }),
    );
    let _ = expect_mcp_ok(&reader_sync);

    let admin_commit = post_mcp_http(
        &daemon,
        &admin_tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {"name": "queue_act", "arguments": {"action": "commit", "ids": ["http-1"], "message": "admin commit"}}
        }),
    );
    assert!(expect_mcp_ok(&admin_commit)["commit_sha"]
        .as_str()
        .is_some());
    daemon.shutdown();
}

#[cfg(unix)]
#[test]
fn http_rpc_meta_list_stale_only_filters_non_stale_records() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_git_kb(tmp.path());
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(cache_dir),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })
    .unwrap();
    let tok = daemon.issue_token("admin").unwrap();
    let created = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({
            "op": "create",
            "params": {"id": "rpc-1", "title": "RPC Entry", "body": "Original claim. ^c1"}
        }),
    );
    assert_eq!(created["ok"], true, "create failed: {created}");
    let hash = created["result"]["content_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    let ver = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({
            "op": "meta_append",
            "params": {
                "id": "rpc-1", "kind": "verification", "target": "^c1",
                "source_ref": "https://example.gov/doc", "note": "checked",
                "data": {"source_tier": "1A"}
            }
        }),
    );
    assert_eq!(ver["ok"], true, "meta_append verification failed: {ver}");
    let cmt = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({
            "op": "meta_append",
            "params": {"id": "rpc-1", "kind": "comment", "note": "plain comment"}
        }),
    );
    assert_eq!(cmt["ok"], true, "meta_append comment failed: {cmt}");
    let patched = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({
            "op": "patch",
            "params": {
                "id": "rpc-1",
                "expect_hash": hash,
                "ops": [{"ReplaceBlock": {"block_id": "^c1", "content": "Modified claim."}}]
            }
        }),
    );
    assert_eq!(patched["ok"], true, "patch failed: {patched}");
    let all = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({"op": "meta_list", "params": {"id": "rpc-1"}}),
    );
    assert_eq!(all["ok"], true, "meta_list failed: {all}");
    assert_eq!(all["result"]["records"].as_array().unwrap().len(), 2);
    let stale = post_http_json(
        &daemon,
        "/api/v2/rpc",
        &tok,
        &json!({"op": "meta_list", "params": {"id": "rpc-1", "stale_only": true}}),
    );
    assert_eq!(stale["ok"], true, "meta_list stale_only failed: {stale}");
    let stale_recs = stale["result"]["records"].as_array().unwrap();
    assert_eq!(stale_recs.len(), 1, "expected 1 stale record: {stale}");
    assert_eq!(
        stale_recs[0]["stale_diff"]["reason"], "content_modified",
        "expected stale_diff on filtered record: {stale}"
    );
    assert_eq!(stale_recs[0]["record"]["kind"], "verification");
    daemon.shutdown();
}

#[test]
fn all_five_skill_install_targets_include_unified_workflow_contract() {
    let tmp = TempDir::new().unwrap();
    let targets = [
        ("claude", ".claude/skills/fes2/SKILL.md"),
        ("codex", ".agents/skills/fes2/SKILL.md"),
        ("cursor", ".cursor/rules/fes2.mdc"),
        ("antigravity", ".gemini/skills/fes2/SKILL.md"),
        ("pi", ".pi/skills/fes2/SKILL.md"),
    ];
    for (target, rel) in targets {
        let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
            .arg("-C")
            .arg(tmp.path())
            .args(["skill", "install", "--target", target])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "skill install {target} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let content = std::fs::read_to_string(tmp.path().join(rel)).unwrap();
        for required in [
            "Output defaults to JSON when piped",
            "## Exit Codes",
            "`4`: `LEASE_HELD`",
            "--outline",
            "fes section",
            "--replace-block",
            "--expect-body-hash",
            "--expect-frontmatter-hash",
            "fes lint --summary --json",
            "fes lint --json || true",
        ] {
            assert!(
                content.contains(required),
                "target '{target}' missing unified guidance '{required}'"
            );
        }
    }
    let repo_pi_skill = include_str!("../../../skills/fes2/SKILL.md");
    let installed_pi =
        std::fs::read_to_string(tmp.path().join(".pi/skills/fes2/SKILL.md")).unwrap();
    assert_eq!(
        installed_pi, repo_pi_skill,
        "fes skill install --target pi must match skills/fes2/SKILL.md byte-for-byte"
    );
}
