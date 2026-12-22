#![allow(clippy::unwrap_used)]

use fes2_engine::{Engine, EngineSession};
use fes2_model::{InitRequest, InitTemplate, Principal, Request, MCP_STATIC_TOOL_COUNT};
use fes2_surfaces::mcp::handle_mcp_message;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) -> String {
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
    String::from_utf8_lossy(&out.stdout).into_owned()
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

fn expect_mcp_ok(resp: &Value) -> (&str, &Value) {
    assert_eq!(resp["result"]["isError"], false, "expected ok MCP: {resp}");
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    (text, &resp["result"]["structuredContent"])
}

fn assert_tools_list_and_schema(sess: &mut EngineSession, kb_dir: &Path, principal: &Principal) {
    let list_resp = handle_mcp_message(
        sess,
        kb_dir,
        principal,
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
    )
    .response
    .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), MCP_STATIC_TOOL_COUNT);
    let find_tool = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap();

    let orient_props = &find_tool("kb_orient")["inputSchema"]["properties"];
    assert!(orient_props["schema_only"].is_object());
    assert!(orient_props["entry_type"].is_object());
    assert!(find_tool("kb_query")["inputSchema"]["properties"]["kb"].is_object());

    let meta_list_props = &find_tool("kb_meta_list")["inputSchema"]["properties"];
    assert!(meta_list_props["stale_only"].is_object());
    assert!(meta_list_props["stale_diff"].is_object());
    assert!(meta_list_props["record_id"].is_object());

    let meta_append_props = &find_tool("kb_meta_append")["inputSchema"]["properties"];
    for prop in [
        "source_tier",
        "source_hash",
        "layer_hash",
        "source_locator",
        "source_excerpt",
        "as_of",
        "from_proviso",
    ] {
        assert!(
            meta_append_props[prop].is_object(),
            "kb_meta_append missing typed property '{prop}'"
        );
    }
    let qa_actions = find_tool("queue_act")["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(qa_actions.iter().any(|v| v == "commit"));
    assert!(qa_actions.iter().any(|v| v == "sync"));

    let schema_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        2,
        "kb_orient",
        json!({"schema_only": true, "entry_type": "backlog_item"}),
    );
    let (schema_txt, schema_json) = expect_mcp_ok(&schema_resp);
    assert!(schema_json["kbs"][0]["types"]["backlog_item"].is_object());
    assert!(schema_json["kbs"][0]["orient_profile_details"].is_object());
    assert!(schema_txt.contains("backlog_item"), "{schema_txt}");
    assert!(schema_txt.contains("orient_profiles"), "{schema_txt}");
}

fn seed_loop_entries(sess: &mut EngineSession, kb_dir: &Path, principal: &Principal) -> String {
    let long_body = "## Findings\n\nFirst detailed paragraph exceeding one hundred characters to confirm kb_get renders the entire untruncated body text cleanly in content[0].text without clipping. ^claim1\n\nSecond paragraph confirming multi-paragraph fidelity end-to-end.\n";
    let create_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        3,
        "kb_create",
        json!({
            "entry_type": "backlog_item",
            "id": "task-loop",
            "title": "MCP Complete Loop Task",
            "fields": {"kind": "feature", "status": "accepted", "priority": "high"},
            "body": long_body
        }),
    );
    let (_, create_json) = expect_mcp_ok(&create_resp);
    let initial_hash = create_json["content_hash"].as_str().unwrap().to_owned();

    for i in 1..=6 {
        let _ = expect_mcp_ok(&call_mcp(
            sess,
            kb_dir,
            principal,
            10 + i,
            "kb_create",
            json!({
                "entry_type": "note",
                "id": format!("note-{i}"),
                "title": format!("Loop Signal Note {i}"),
                "body": format!("Signal marker alpha-{i} for query text test.")
            }),
        ));
    }
    initial_hash
}

fn assert_rich_read_orient_and_query_text(
    sess: &mut EngineSession,
    kb_dir: &Path,
    principal: &Principal,
    initial_hash: &str,
) {
    let get_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        20,
        "kb_get",
        json!({"id": "task-loop"}),
    );
    let (get_txt, get_json) = expect_mcp_ok(&get_resp);
    assert!(get_txt.contains("Second paragraph confirming multi-paragraph fidelity"));
    assert!(get_txt.contains(initial_hash));
    assert!(get_txt.contains("priority=high"));
    assert!(get_txt.contains("body_hash:"));
    assert_eq!(get_json["id"], "task-loop");

    let outline_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        21,
        "kb_get",
        json!({"id": "task-loop", "outline": true}),
    );
    let (outline_txt, _) = expect_mcp_ok(&outline_resp);
    assert!(outline_txt.contains("Findings") && outline_txt.contains("^claim1"));

    let batch_no_fields = call_mcp(
        sess,
        kb_dir,
        principal,
        211,
        "kb_get",
        json!({"ids": ["task-loop", "note-1"], "include_fields": false}),
    );
    let (bnf_txt, bnf_json) = expect_mcp_ok(&batch_no_fields);
    assert!(
        !bnf_txt.contains("fields:"),
        "batch include_fields=false leaked fields:\n{bnf_txt}"
    );
    for item in bnf_json["entries"].as_array().unwrap() {
        assert!(item.get("fields").is_none() || item["fields"].is_null());
    }
    let batch_with_fields = call_mcp(
        sess,
        kb_dir,
        principal,
        212,
        "kb_get",
        json!({"ids": ["task-loop", "note-1"], "include_fields": true}),
    );
    let (bwf_txt, bwf_json) = expect_mcp_ok(&batch_with_fields);
    assert!(
        bwf_txt.contains("fields:") && bwf_txt.contains("priority=high"),
        "{bwf_txt}"
    );
    assert_eq!(bwf_json["entries"][0]["fields"]["priority"], "high");

    let sec_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        22,
        "kb_section",
        json!({"id": "task-loop", "block": "^claim1"}),
    );
    let (sec_txt, sec_json) = expect_mcp_ok(&sec_resp);
    let val_hash = sec_json["value_hash"].as_str().unwrap();
    assert!(sec_txt.contains(val_hash), "{sec_txt}");
    assert!(
        sec_txt.contains("without clipping. ^claim1"),
        "kb_section must render full block text:\n{sec_txt}"
    );

    let orient_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        23,
        "kb_orient",
        json!({"id": "task-loop"}),
    );
    let (orient_txt, _) = expect_mcp_ok(&orient_resp);
    assert!(
        orient_txt.lines().count() > 6,
        "kb_orient should render full budgeted brief (>6 lines):\n{orient_txt}"
    );
    assert!(orient_txt.contains("Second paragraph confirming multi-paragraph fidelity"));

    let query_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        24,
        "kb_query",
        json!({"kb": "proj", "text": "Signal marker", "limit": 6}),
    );
    let (query_txt, query_json) = expect_mcp_ok(&query_resp);
    assert_eq!(query_json["hits"].as_array().unwrap().len(), 6);
    for i in 1..=6 {
        assert!(
            query_txt.contains(&format!("proj:note-{i}")),
            "kb_query content[0].text missing hit note-{i}:\n{query_txt}"
        );
    }
    assert!(!query_txt.contains("hash="), "{query_txt}");
}

fn assert_meta_verify_and_proviso(sess: &mut EngineSession, kb_dir: &Path, principal: &Principal) {
    let ver_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        25,
        "kb_meta_append",
        json!({
            "id": "task-loop",
            "kind": "verification",
            "target": "^claim1",
            "source_ref": "https://example.gov/docket/123",
            "source_tier": "1A",
            "source_hash": "sha256:0123456789abcdef",
            "layer_hash": "sha256:fedcba9876543210",
            "source_locator": "page:2,line:7",
            "source_excerpt": "Verbatim primary text",
            "as_of": "2026-12-18",
            "note": "Verified against archived primary docket"
        }),
    );
    let (ver_txt, ver_json) = expect_mcp_ok(&ver_resp);
    assert_eq!(ver_json["epistemic"]["state"], "verified");
    let rec_data = &ver_json["records"][0]["record"]["data"];
    assert_eq!(rec_data["source_tier"], "1A");
    assert_eq!(rec_data["source_hash"], "sha256:0123456789abcdef");
    assert_eq!(rec_data["layer_hash"], "sha256:fedcba9876543210");
    assert_eq!(rec_data["source_locator"], "page:2,line:7");
    assert_eq!(rec_data["source_excerpt"], "Verbatim primary text");
    assert_eq!(rec_data["as_of"], "2026-12-18");
    assert!(ver_txt.contains("[FRESH]"), "{ver_txt}");

    let prov_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        26,
        "kb_meta_append",
        json!({
            "id": "task-loop",
            "kind": "sweep",
            "from_proviso": {
                "outcome": "VerifiedAbsence",
                "source": "sec_edgar",
                "query": "missing-filing-xyz",
                "coverage": {"is_clean": true}
            }
        }),
    );
    let (_, prov_json) = expect_mcp_ok(&prov_resp);
    assert_eq!(prov_json["records"].as_array().unwrap().len(), 2);
}

fn assert_meta_legacy_and_sweep_as_of(
    sess: &mut EngineSession,
    kb_dir: &Path,
    principal: &Principal,
) {
    // Backwards-compatible legacy data:{} + from_proviso Hit verification on note-1
    let legacy_ver = call_mcp(
        sess,
        kb_dir,
        principal,
        261,
        "kb_meta_append",
        json!({
            "id": "note-1",
            "kind": "verification",
            "source_ref": "https://example.org/legacy-source",
            "data": {"source_tier": "1B", "as_of": "2026-12-18"},
            "note": "Legacy data map still works"
        }),
    );
    let (_, legacy_json) = expect_mcp_ok(&legacy_ver);
    assert_eq!(legacy_json["epistemic"]["state"], "verified");
    assert_eq!(
        legacy_json["records"][0]["record"]["data"]["source_tier"],
        "1B"
    );

    let hit_ver = call_mcp(
        sess,
        kb_dir,
        principal,
        262,
        "kb_meta_append",
        json!({
            "id": "note-2",
            "kind": "verification",
            "source_tier": "1A",
            "from_proviso": {
                "outcome": "Hit",
                "target": "https://example.gov/filing/99",
                "raw_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "matches": [{"page": 3, "text": "Confirmed figure"}]
            }
        }),
    );
    let (_, hit_json) = expect_mcp_ok(&hit_ver);
    assert_eq!(hit_json["epistemic"]["state"], "verified");
    assert_eq!(
        hit_json["records"][0]["record"]["data"]["source_tier"],
        "1A"
    );
    assert_eq!(
        hit_json["records"][0]["record"]["data"]["source_locator"],
        "page:3"
    );

    let sweep_as_of = call_mcp(
        sess,
        kb_dir,
        principal,
        263,
        "kb_meta_append",
        json!({
            "id": "note-3",
            "kind": "sweep",
            "as_of": "2026-12-18",
            "note": "No filings found as of 2026-12-18"
        }),
    );
    let (_, sweep_json) = expect_mcp_ok(&sweep_as_of);
    assert_eq!(
        sweep_json["records"][0]["record"]["data"]["as_of"],
        "2026-12-18"
    );
}

fn assert_patch_stale_sync_and_commit(
    sess: &mut EngineSession,
    kb_dir: &Path,
    principal: &Principal,
    initial_hash: &str,
) {
    let dry_patch = call_mcp(
        sess,
        kb_dir,
        principal,
        27,
        "kb_patch",
        json!({
            "id": "task-loop",
            "expect_hash": initial_hash,
            "dry_run": true,
            "ops": [{"op": "replace_block", "block_id": "^claim1", "content": "Updated claim text after audit."}]
        }),
    );
    let (dry_txt, _) = expect_mcp_ok(&dry_patch);
    assert!(dry_txt.contains("dry_run=true") && dry_txt.contains("Updated claim text"));

    let _ = expect_mcp_ok(&call_mcp(
        sess,
        kb_dir,
        principal,
        28,
        "kb_patch",
        json!({
            "id": "task-loop",
            "expect_hash": initial_hash,
            "ops": [{"op": "replace_block", "block_id": "^claim1", "content": "Updated claim text after audit."}]
        }),
    ));

    let stale_only = call_mcp(
        sess,
        kb_dir,
        principal,
        29,
        "kb_meta_list",
        json!({"id": "task-loop", "stale_only": true}),
    );
    let (so_txt, so_json) = expect_mcp_ok(&stale_only);
    assert_eq!(so_json["records"].as_array().unwrap().len(), 1);
    assert!(so_txt.contains("records=1"), "{so_txt}");
    assert!(so_txt.contains("[STALE]"), "{so_txt}");
    assert!(
        !so_txt.contains("sec_edgar") && !so_txt.contains("sweep"),
        "stale_only text must omit non-stale sweep records:\n{so_txt}"
    );

    let stale_diff = call_mcp(
        sess,
        kb_dir,
        principal,
        30,
        "kb_meta_list",
        json!({"id": "task-loop", "stale_diff": true}),
    );
    let (sd_txt, sd_json) = expect_mcp_ok(&stale_diff);
    assert_eq!(sd_json["stale_count"], 1);
    assert!(sd_txt.contains("stale_diffs=1"), "{sd_txt}");
    assert!(
        sd_txt.contains("Updated claim text after audit"),
        "{sd_txt}"
    );

    let bad_record_diff = call_mcp(
        sess,
        kb_dir,
        principal,
        301,
        "kb_meta_list",
        json!({"id": "task-loop", "stale_diff": true, "record_id": "m-does-not-exist"}),
    );
    assert_eq!(bad_record_diff["result"]["isError"], true);
    let bad_rec_err: Value = serde_json::from_str(
        bad_record_diff["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bad_rec_err["code"], "NOT_FOUND", "{bad_rec_err}");
}

fn assert_sync_and_commit(sess: &mut EngineSession, kb_dir: &Path, principal: &Principal) {
    let sync_resp = call_mcp(
        sess,
        kb_dir,
        principal,
        31,
        "queue_act",
        json!({"action": "sync", "kb": "proj"}),
    );
    let (sync_txt, sync_json) = expect_mcp_ok(&sync_resp);
    assert_eq!(sync_json["kbs_synced"], json!(["proj"]));
    assert!(sync_txt.contains("synced [proj]"), "{sync_txt}");

    let commit_dry = call_mcp(
        sess,
        kb_dir,
        principal,
        32,
        "queue_act",
        json!({"action": "commit", "ids": ["task-loop"], "message": "Ship task-loop", "dry_run": true}),
    );
    let (cdry_txt, cdry_json) = expect_mcp_ok(&commit_dry);
    assert_eq!(cdry_json["dry_run"], true);
    assert!(cdry_txt.contains("dry-run"), "{cdry_txt}");

    let commit_live = call_mcp(
        sess,
        kb_dir,
        principal,
        33,
        "queue_act",
        json!({"action": "commit", "ids": ["task-loop"], "message": "Ship task-loop"}),
    );
    let (clive_txt, clive_json) = expect_mcp_ok(&commit_live);
    let sha = clive_json["commit_sha"].as_str().unwrap();
    assert!(!sha.is_empty());
    assert!(clive_txt.contains(sha), "{clive_txt}");
    let log_out = git(kb_dir, &["log", "-n", "1", "--stat"]);
    assert!(log_out.contains("Ship task-loop"), "{log_out}");
    assert!(log_out.contains("task-loop.md"), "{log_out}");
    assert!(log_out.contains(".kb/meta/"), "{log_out}");
}

#[test]
fn mcp_complete_agent_loop_rich_text_schema_meta_stale_diff_sync_and_commit() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = init_git_kb(tmp.path());
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    let mut sess = engine.open_session().unwrap();
    let principal = Principal::local("loop-agent");

    assert_tools_list_and_schema(&mut sess, &kb_dir, &principal);
    let initial_hash = seed_loop_entries(&mut sess, &kb_dir, &principal);
    assert_rich_read_orient_and_query_text(&mut sess, &kb_dir, &principal, &initial_hash);
    assert_meta_verify_and_proviso(&mut sess, &kb_dir, &principal);
    assert_meta_legacy_and_sweep_as_of(&mut sess, &kb_dir, &principal);
    assert_patch_stale_sync_and_commit(&mut sess, &kb_dir, &principal, &initial_hash);
    assert_sync_and_commit(&mut sess, &kb_dir, &principal);
}
