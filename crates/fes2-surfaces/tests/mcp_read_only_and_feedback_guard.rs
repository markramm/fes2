#![allow(clippy::unwrap_used)]

use crate::common;

use common::isolated_command;
use fes2_engine::Engine;
use fes2_model::{ErrorCode, FeedbackRequest, Principal, Request};
use fes2_surfaces::mcp::{handle_mcp_message, handle_mcp_message_in_mode, McpServerMode};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use tempfile::TempDir;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

fn seed_read_only_library(
    tmp: &Path,
) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    let ws = tmp.join("ws");
    let ro_kb = ws.join("ro-kb");
    let cache = tmp.join("cache");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(ro_kb.join("notes")).unwrap();
    std::fs::write(
        ro_kb.join("kb.yaml"),
        "version: 1\nname: ro-kb\ndescription: Read-only test KB\ntypes:\n  note:\n    dir: notes\n",
    )
    .unwrap();
    std::fs::write(
        ro_kb.join("notes/hello.md"),
        "---\nid: hello\ntitle: Hello\ntype: note\n---\n\n# Hello\n\nBody.\n",
    )
    .unwrap();
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"desktop\"\n\n[kbs]\nro-kb = { path = \"ro-kb\", read_only = true }\n",
    )
    .unwrap();
    (ws, ro_kb, cache)
}

fn list_all_paths(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
            if path.is_dir() {
                stack.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn kb_feedback_refuses_targets_inside_read_only_mount_without_creating_files() {
    let tmp = TempDir::new().unwrap();
    let (ws, ro_kb, cache) = seed_read_only_library(tmp.path());
    let before = list_all_paths(&ro_kb);

    let engine = Engine::new(&ws).with_cache_dir(&cache);
    let mut session = engine.open_session().unwrap();
    let principal = Principal::local("desktop");

    // 1. Direct nested subdir inside read-only KB via MCP kb_feedback
    let target_nested = ro_kb.join("fb").join("deep");
    let call_nested = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "kb_feedback",
            "arguments": {
                "slug": "probe",
                "friction": "must not write into read-only mount",
                "dir": target_nested.to_string_lossy()
            }
        }
    })
    .to_string();
    let resp = handle_mcp_message(&mut session, &ws, &principal, &call_nested)
        .response
        .unwrap();
    assert_eq!(resp["result"]["isError"], json!(true));
    let err_text = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        err_text.contains("PERMISSION_DENIED") && err_text.contains("read_only"),
        "expected PERMISSION_DENIED read_only error, got: {err_text}"
    );

    // 2. Traversal via '..' into read-only KB via Engine::execute
    let traversal = ws.join("other").join("..").join("ro-kb").join("escaped-fb");
    let err = engine
        .execute(Request::Feedback(FeedbackRequest {
            dir: traversal,
            slug: "trav".into(),
            persona: "agent".into(),
            command_context: "test".into(),
            friction: "must refuse".into(),
            worked_well: None,
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);

    // 3. Symlink pointing into read-only KB (Unix)
    #[cfg(unix)]
    {
        let link_path = tmp.path().join("link-to-ro");
        std::os::unix::fs::symlink(&ro_kb, &link_path).unwrap();
        let via_link = link_path.join("fb-via-link");
        let err_link = engine
            .execute(Request::Feedback(FeedbackRequest {
                dir: via_link,
                slug: "symlink".into(),
                persona: "agent".into(),
                command_context: "test".into(),
                friction: "must refuse".into(),
                worked_well: None,
            }))
            .unwrap_err();
        assert_eq!(err_link.code, ErrorCode::PermissionDenied);
    }

    // 4. Read-only KB directory tree is byte/path-identical (no fb/, no .kb/.tmp/.gitignore)
    assert_eq!(list_all_paths(&ro_kb), before);
    assert!(!ro_kb.join(".kb").exists());

    // 5. Feedback outside the read-only mount still works in ReadWrite mode
    let outside = tmp.path().join("outside-feedback");
    let call_outside = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "kb_feedback",
            "arguments": {
                "slug": "ok-outside",
                "friction": "allowed outside ro mount",
                "dir": outside.to_string_lossy()
            }
        }
    })
    .to_string();
    let resp_ok = handle_mcp_message(&mut session, &ws, &principal, &call_outside)
        .response
        .unwrap();
    assert_eq!(resp_ok["result"]["isError"], json!(false));
    assert!(outside.is_dir());
    assert_eq!(list_all_paths(&ro_kb), before);
}

#[test]
fn mcp_read_only_mode_exposes_only_eight_read_tools_and_refuses_all_write_tools() {
    let tmp = TempDir::new().unwrap();
    let (ws, ro_kb, cache) = seed_read_only_library(tmp.path());
    let engine = Engine::new(&ws).with_cache_dir(&cache);
    let mut session = engine.open_session().unwrap();
    let principal = Principal::local("desktop");

    let list_req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}).to_string();
    let list_resp = handle_mcp_message_in_mode(
        &mut session,
        &ws,
        &principal,
        &list_req,
        McpServerMode::ReadOnly,
    )
    .response
    .unwrap();
    let tools = list_resp["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        vec![
            "kb_orient",
            "kb_query",
            "kb_get",
            "kb_section",
            "kb_neighbors",
            "kb_meta_list",
            "kb_lint",
            "queue_inspect",
        ]
    );
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(true));
    }

    // Read tool succeeds
    let orient_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "kb_orient", "arguments": {} }
    })
    .to_string();
    let orient_resp = handle_mcp_message_in_mode(
        &mut session,
        &ws,
        &principal,
        &orient_req,
        McpServerMode::ReadOnly,
    )
    .response
    .unwrap();
    assert_eq!(orient_resp["result"]["isError"], json!(false));

    // Every write tool is refused with PERMISSION_DENIED before execution (even outside KB)
    let outside_fb = tmp.path().join("should-never-exist");
    let write_calls = [
        ("kb_create", json!({"title": "Nope"})),
        ("kb_patch", json!({"id": "hello", "ops": []})),
        (
            "kb_move",
            json!({"id": "hello", "new_rel_path": "notes/x.md", "expect_hash": "blake3:0"}),
        ),
        (
            "kb_delete",
            json!({"id": "hello", "expect_hash": "blake3:0"}),
        ),
        ("kb_meta_append", json!({"id": "hello", "note": "x"})),
        ("queue_act", json!({"action": "sync"})),
        (
            "kb_feedback",
            json!({
                "slug": "blocked",
                "friction": "blocked by --read-only",
                "dir": outside_fb.to_string_lossy()
            }),
        ),
    ];
    for (idx, (tool, args)) in write_calls.iter().enumerate() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 10 + idx,
            "method": "tools/call",
            "params": { "name": tool, "arguments": args }
        })
        .to_string();
        let resp = handle_mcp_message_in_mode(
            &mut session,
            &ws,
            &principal,
            &req,
            McpServerMode::ReadOnly,
        )
        .response
        .unwrap();
        assert_eq!(resp["result"]["isError"], json!(true), "tool={tool}");
        let err_text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            err_text.contains("PERMISSION_DENIED") && err_text.contains("read_only"),
            "tool={tool} got: {err_text}"
        );
    }
    assert!(!outside_fb.exists());
    assert!(!ro_kb.join(".kb").exists());
}

#[test]
fn cli_fes_mcp_read_only_flag_and_env_var_enforce_read_only_over_stdio() {
    let tmp = TempDir::new().unwrap();
    let (ws, _ro_kb, cache) = seed_read_only_library(tmp.path());
    let outside_fb = tmp.path().join("cli-fb-blocked");

    let input = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_orient","arguments":{}}}),
        json!({
            "jsonrpc":"2.0",
            "id":3,
            "method":"tools/call",
            "params":{
                "name":"kb_feedback",
                "arguments":{
                    "slug":"no",
                    "friction":"no",
                    "dir": outside_fb.to_string_lossy()
                }
            }
        })
    );

    for use_env in [false, true] {
        let mut cmd = isolated_command(fes_bin());
        cmd.arg("mcp").arg("-C").arg(&ws);
        if use_env {
            cmd.env("FES2_MCP_READ_ONLY", "1");
        } else {
            cmd.arg("--read-only");
        }
        cmd.env("FES2_CACHE_DIR", &cache)
            .env("FES2_NO_DAEMON", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd.spawn().unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let responses: Vec<Value> = stdout
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(responses.len(), 3, "use_env={use_env}");
        assert_eq!(
            responses[0]["result"]["tools"].as_array().unwrap().len(),
            8,
            "use_env={use_env}"
        );
        assert_eq!(responses[1]["result"]["isError"], json!(false));
        assert_eq!(responses[2]["result"]["isError"], json!(true));
        let err_text = responses[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        assert!(err_text.contains("PERMISSION_DENIED"));
    }
    assert!(!outside_fb.exists());
}
