#![allow(clippy::unwrap_used)]

use fes2_engine::{Engine, EngineSession};
use fes2_model::{InitRequest, InitTemplate, Principal, Request};
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn init_kb(root: &Path) -> (PathBuf, PathBuf) {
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
    (kb_dir, cache_dir)
}

fn call_mcp(
    sess: &mut EngineSession,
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

fn expect_mcp_err(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], true, "expected err MCP: {resp}");
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

fn seed_task(sess: &mut EngineSession, kb_dir: &Path, principal: &Principal) {
    let resp = call_mcp(
        sess,
        kb_dir,
        principal,
        1,
        "kb_create",
        json!({
            "entry_type": "backlog_item",
            "id": "task-m",
            "title": "Matrix Task",
            "fields": {"kind": "feature", "status": "accepted"},
            "body": "Body line."
        }),
    );
    assert_eq!(resp["result"]["isError"], false, "seed failed: {resp}");
}

#[test]
fn mcp_queue_inspect_and_act_complete_action_rejection_matrix() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("matrix-agent");
    seed_task(&mut sess, &kb_dir, &principal);

    // Every one of the 8 queue_inspect actions + 12 queue_act actions + unknown action
    let cases = [
        ("queue_inspect", json!({"action": "board", "since": "24h"})),
        ("queue_inspect", json!({"action": "ready", "undated": true})),
        (
            "queue_inspect",
            json!({"action": "check_ready", "id": "task-m", "leaf_only": true}),
        ),
        (
            "queue_inspect",
            json!({"action": "review_queue", "for": "alice"}),
        ),
        ("queue_inspect", json!({"action": "oldest", "since": "24h"})),
        (
            "queue_inspect",
            json!({"action": "retest_due", "kind": "help"}),
        ),
        ("queue_inspect", json!({"action": "asks", "undated": true})),
        (
            "queue_inspect",
            json!({"action": "pulse", "leaf_only": true}),
        ),
        ("queue_inspect", json!({"action": "bogus_inspect"})),
        ("queue_act", json!({"action": "pull_next", "id": "task-m"})),
        (
            "queue_act",
            json!({"action": "claim", "id": "task-m", "worker_id": "w1", "reason": "nope"}),
        ),
        (
            "queue_act",
            json!({"action": "heartbeat", "id": "task-m", "worker_id": "w1", "durable": true}),
        ),
        (
            "queue_act",
            json!({"action": "release", "id": "task-m", "ttl_secs": 60}),
        ),
        (
            "queue_act",
            json!({"action": "submit", "id": "task-m", "verdict": "approved"}),
        ),
        (
            "queue_act",
            json!({"action": "review", "id": "task-m", "verdict": "approved", "awaiting": "ops"}),
        ),
        (
            "queue_act",
            json!({"action": "park", "id": "task-m", "awaiting": "ops", "dry_run": true}),
        ),
        (
            "queue_act",
            json!({"action": "unpark", "id": "task-m", "retest_after": "2027-01-01"}),
        ),
        (
            "queue_act",
            json!({"action": "absorb", "id": "task-m", "note": "x", "force": true}),
        ),
        (
            "queue_act",
            json!({"action": "transition", "id": "task-m", "to_status": "done", "embed": true}),
        ),
        (
            "queue_act",
            json!({"action": "commit", "ids": ["task-m"], "message": "m", "force": true}),
        ),
        ("queue_act", json!({"action": "sync", "ids": ["task-m"]})),
        ("queue_act", json!({"action": "bogus_act"})),
    ];

    for (idx, (tool, args)) in cases.into_iter().enumerate() {
        let resp = call_mcp(&mut sess, &kb_dir, &principal, 10 + idx, tool, args);
        let err = expect_mcp_err(&resp);
        assert_eq!(
            err["code"], "INVALID_ARGUMENT",
            "case {idx} ({tool}) expected INVALID_ARGUMENT: {err}"
        );
        assert!(
            err["did_you_mean"]
                .as_array()
                .is_some_and(|a| !a.is_empty()),
            "case {idx} ({tool}) expected non-empty did_you_mean: {err}"
        );
    }
}

#[test]
fn mcp_rejects_promoted_verification_fields_on_non_verification_kinds_and_bad_types() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("meta-agent");
    seed_task(&mut sess, &kb_dir, &principal);

    let promoted = [
        ("source_tier", "1A"),
        ("source_hash", "sha256:abc"),
        ("layer_hash", "sha256:def"),
        ("source_locator", "page:1"),
        ("source_excerpt", "quote"),
        ("as_of", "2026-12-18"),
    ];
    let mut req_id = 100;
    for (field, val) in promoted {
        for kind in [None, Some("comment"), Some("work_log")] {
            let mut args = json!({"id": "task-m", "note": "n"});
            args[field] = json!(val);
            if let Some(k) = kind {
                args["kind"] = json!(k);
            }
            let err = expect_mcp_err(&call_mcp(
                &mut sess,
                &kb_dir,
                &principal,
                req_id,
                "kb_meta_append",
                args,
            ));
            req_id += 1;
            assert_eq!(
                err["code"], "INVALID_ARGUMENT",
                "field={field} kind={kind:?}: {err}"
            );
            let hints = err["did_you_mean"].as_array().unwrap();
            assert!(
                hints.iter().any(|h| h == "verification"),
                "expected 'verification' hint for {field} on {kind:?}: {err}"
            );
        }
        if field != "as_of" {
            let mut args = json!({"id": "task-m", "kind": "sweep", "note": "n"});
            args[field] = json!(val);
            let err = expect_mcp_err(&call_mcp(
                &mut sess,
                &kb_dir,
                &principal,
                req_id,
                "kb_meta_append",
                args,
            ));
            req_id += 1;
            assert_eq!(err["code"], "INVALID_ARGUMENT", "sweep {field}: {err}");
        }
    }

    // Non-string data value vs top-level promoted field gives clear type error
    let num_err = expect_mcp_err(&call_mcp(
        &mut sess,
        &kb_dir,
        &principal,
        req_id,
        "kb_meta_append",
        json!({
            "id": "task-m",
            "kind": "verification",
            "source_ref": "https://example.org",
            "source_tier": "1A",
            "data": {"source_tier": 1},
            "note": "checked"
        }),
    ));
    assert_eq!(num_err["code"], "INVALID_ARGUMENT");
    assert!(
        num_err["message"]
            .as_str()
            .unwrap()
            .contains("must be a string"),
        "expected 'must be a string' error: {num_err}"
    );
}

#[test]
fn mcp_from_proviso_meta_list_and_orient_strict_rejections_and_flag_scrubbing() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("proviso-agent");
    seed_task(&mut sess, &kb_dir, &principal);

    let sweep_payload = json!({
        "outcome": "VerifiedAbsence", "source": "sec_edgar",
        "query": "missing", "coverage": {"is_clean": true}
    });
    let hit_payload = json!({
        "outcome": "Hit", "target": "https://example.gov/doc",
        "raw_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "matches": [{"page": 1, "text": "confirmed"}]
    });

    let bad_calls = [
        // from_proviso sweep (explicit & inferred) + source_tier rejected
        (
            "kb_meta_append",
            json!({"id": "task-m", "kind": "sweep", "source_tier": "1A", "from_proviso": sweep_payload}),
        ),
        (
            "kb_meta_append",
            json!({"id": "task-m", "source_tier": "1A", "from_proviso": sweep_payload}),
        ),
        // from_proviso verify + scope rejected
        (
            "kb_meta_append",
            json!({"id": "task-m", "kind": "verification", "scope": "all", "from_proviso": hit_payload}),
        ),
        // from_proviso + unsupported extra data key rejected
        (
            "kb_meta_append",
            json!({"id": "task-m", "kind": "verification", "from_proviso": hit_payload, "data": {"bogus": "x"}}),
        ),
        // from_proviso top-level vs data conflict rejected
        (
            "kb_meta_append",
            json!({"id": "task-m", "kind": "verification", "source_tier": "1A", "data": {"source_tier": "2"}, "from_proviso": hit_payload}),
        ),
        // from_proviso non-object payload rejected
        (
            "kb_meta_append",
            json!({"id": "task-m", "kind": "verification", "from_proviso": "not-an-object"}),
        ),
        // kb_meta_list stale_diff + stale_only rejected
        (
            "kb_meta_list",
            json!({"id": "task-m", "stale_diff": true, "stale_only": true}),
        ),
        // kb_orient schema_only: false + entry_type rejected
        (
            "kb_orient",
            json!({"schema_only": false, "entry_type": "note"}),
        ),
    ];
    for (idx, (tool, args)) in bad_calls.into_iter().enumerate() {
        let err = expect_mcp_err(&call_mcp(
            &mut sess,
            &kb_dir,
            &principal,
            200 + idx,
            tool,
            args,
        ));
        assert_eq!(err["code"], "INVALID_ARGUMENT", "case {idx}: {err}");
    }

    // CLI flag scrubbing in MCP error responses (no --from-proviso / --source-tier / --layer-hash / fes meta log)
    let scrubbed_cases = [
        json!({"id": "task-m", "kind": "verification", "note": "missing source"}),
        json!({"id": "task-m", "kind": "verification", "from_proviso": {"outcome": "Unknown"}}),
    ];
    for (idx, args) in scrubbed_cases.into_iter().enumerate() {
        let err = expect_mcp_err(&call_mcp(
            &mut sess,
            &kb_dir,
            &principal,
            300 + idx,
            "kb_meta_append",
            args,
        ));
        let serialized = err.to_string();
        for forbidden in [
            "--from-proviso",
            "--source-tier",
            "--layer-hash",
            "fes meta log",
            "fes meta sweep",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "MCP error leaked CLI flag '{forbidden}': {serialized}"
            );
        }
    }
}
