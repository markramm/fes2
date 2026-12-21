#![allow(clippy::unwrap_used)]
//! Contract: no CLI-only affordance (`--flag`, `fes <cmd>`, `fes2 <cmd>`) may leak
//! through an MCP error, for any engine `ErrorCode` or any engine hint string.

use fes2_engine::Engine;
use fes2_model::{ErrorCode, FesError, InitRequest, InitTemplate, Principal, Request};
use fes2_surfaces::mcp::{handle_mcp_message, handle_mcp_message_with};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

/// Exhaustive on purpose: adding an `ErrorCode` variant fails to compile here until covered.
fn all_error_codes() -> Vec<ErrorCode> {
    let codes = vec![
        ErrorCode::NotFound,
        ErrorCode::Ambiguous,
        ErrorCode::DuplicateId,
        ErrorCode::ValidationFailed,
        ErrorCode::TransitionDenied,
        ErrorCode::Conflict,
        ErrorCode::TruncatedReadWriteRefused,
        ErrorCode::MetaItemUnmatched,
        ErrorCode::UnsafeYamlConstruct,
        ErrorCode::SchemaMismatch,
        ErrorCode::LibraryTrustViolation,
        ErrorCode::OutsideKbRoot,
        ErrorCode::KbNotFound,
        ErrorCode::ProtocolNotBound,
        ErrorCode::LeaseHeld,
        ErrorCode::PermissionDenied,
        ErrorCode::InvalidArgument,
        ErrorCode::IoError,
        ErrorCode::IndexError,
    ];
    for code in &codes {
        match code {
            ErrorCode::NotFound
            | ErrorCode::Ambiguous
            | ErrorCode::DuplicateId
            | ErrorCode::ValidationFailed
            | ErrorCode::TransitionDenied
            | ErrorCode::Conflict
            | ErrorCode::TruncatedReadWriteRefused
            | ErrorCode::MetaItemUnmatched
            | ErrorCode::UnsafeYamlConstruct
            | ErrorCode::SchemaMismatch
            | ErrorCode::LibraryTrustViolation
            | ErrorCode::OutsideKbRoot
            | ErrorCode::KbNotFound
            | ErrorCode::ProtocolNotBound
            | ErrorCode::LeaseHeld
            | ErrorCode::PermissionDenied
            | ErrorCode::InvalidArgument
            | ErrorCode::IoError
            | ErrorCode::IndexError => {}
        }
    }
    codes
}

fn leaks_cli(text: &str) -> bool {
    let bytes = text.as_bytes();
    let token = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
    let flag = (0..bytes.len().saturating_sub(2)).any(|i| {
        bytes[i] == b'-'
            && bytes[i + 1] == b'-'
            && bytes[i + 2].is_ascii_alphabetic()
            && (i == 0 || !token(bytes[i - 1]))
    });
    let word_boundary = |needle: &str| {
        text.match_indices(needle).any(|(i, _)| {
            i == 0 || !(token(bytes[i - 1]) || bytes[i - 1] == b'.' || bytes[i - 1] == b'/')
        })
    };
    flag || word_boundary("fes ") || word_boundary("fes2 ")
}

/// Every double-quoted string literal in non-test engine source that mentions a CLI affordance.
fn harvest_cli_flavoured_literals() -> Vec<String> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for krate in ["fes2-engine", "fes2-model", "fes2-index", "fes2-patch"] {
        collect_rs(&crates.join(krate).join("src"), &mut files);
    }
    let mut out = Vec::new();
    for file in files {
        let src = std::fs::read_to_string(&file).unwrap();
        let prod = src.split("#[cfg(test)]").next().unwrap_or("");
        for line in prod.lines().filter(|l| !l.trim_start().starts_with("//")) {
            out.extend(
                string_literals(line)
                    .into_iter()
                    .filter(|lit| leaks_cli(lit)),
            );
        }
    }
    out.sort();
    out.dedup();
    out
}

fn collect_rs(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

fn string_literals(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut lits = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let quote_char =
            chars[i] == '"' && !(i > 0 && chars[i - 1] == '\'' && chars.get(i + 1) == Some(&'\''));
        if !quote_char {
            i += 1;
            continue;
        }
        let mut lit = String::new();
        i += 1;
        while i < chars.len() && chars[i] != '"' {
            if chars[i] == '\\' && i + 1 < chars.len() {
                i += 1;
                lit.push(if chars[i] == 'n' { ' ' } else { chars[i] });
            } else {
                lit.push(chars[i]);
            }
            i += 1;
        }
        lits.push(lit);
        i += 1;
    }
    lits
}

fn mcp_error_text(cwd: &Path, code: ErrorCode, hint: &str) -> String {
    let raw = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "kb_get", "arguments": {"ids": ["probe"]}}
    })
    .to_string();
    let hint = hint.to_owned();
    let res = handle_mcp_message_with(cwd, &raw, move |_req: Request| {
        Err(FesError::new(code, hint.clone()).with_suggestion(hint.clone()))
    })
    .response
    .unwrap();
    assert_eq!(res["result"]["isError"], true, "{res}");
    res["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn every_error_code_and_engine_hint_is_clean_over_mcp() {
    let literals = harvest_cli_flavoured_literals();
    assert!(
        literals.len() > 50,
        "harvest looks vacuous ({} literals)",
        literals.len()
    );
    let cwd = TempDir::new().unwrap();
    let mut leaked = Vec::new();
    for code in all_error_codes() {
        for lit in &literals {
            let text = mcp_error_text(cwd.path(), code, lit);
            if leaks_cli(&text) {
                leaked.push(format!("{code:?}: {lit:?} -> {text}"));
            }
        }
    }
    assert!(
        leaked.is_empty(),
        "CLI affordances leaked over MCP ({} cases), first: {:#?}",
        leaked.len(),
        &leaked[..leaked.len().min(5)]
    );
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
}

fn call(
    sess: &mut fes2_engine::EngineSession,
    cwd: &Path,
    principal: &Principal,
    name: &str,
    args: Value,
) -> Value {
    let req = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": args}
    });
    handle_mcp_message(sess, cwd, principal, &req.to_string())
        .response
        .unwrap()
}

fn setup_kb(root: &Path) -> (PathBuf, Engine) {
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
    let engine = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    (kb_dir, engine)
}

#[test]
fn real_engine_errors_over_mcp_carry_no_cli_affordances() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, engine) = setup_kb(tmp.path());
    let mut sess = engine.open_session().unwrap();
    let who = Principal::local("hygiene");

    let created = call(
        &mut sess,
        &kb_dir,
        &who,
        "kb_create",
        json!({"entry_type": "backlog_item", "id": "t-1", "title": "T",
               "fields": {"kind": "feature", "status": "accepted"},
               "body": "Line one.\nLine two.\nLine three.\n"}),
    );
    assert_eq!(created["result"]["isError"], false, "{created}");
    let claimed = call(
        &mut sess,
        &kb_dir,
        &who,
        "queue_act",
        json!({"action": "claim", "id": "t-1", "worker_id": "w1"}),
    );
    assert_eq!(claimed["result"]["isError"], false, "{claimed}");
    let truncated = call(
        &mut sess,
        &kb_dir,
        &who,
        "kb_get",
        json!({"ids": ["t-1"], "max_body_lines": 1}),
    );
    let trunc_hash = truncated["result"]["structuredContent"]["content_hash"]
        .as_str()
        .or_else(|| truncated["result"]["structuredContent"]["entries"][0]["content_hash"].as_str())
        .unwrap()
        .to_owned();

    let cases: Vec<(&str, Value, &str)> = vec![
        (
            "queue_act",
            json!({"action": "claim", "id": "t-1", "worker_id": "w2"}),
            "LEASE_HELD",
        ),
        (
            "queue_act",
            json!({"action": "release", "id": "t-1", "worker_id": "w2"}),
            "LEASE_HELD",
        ),
        ("kb_get", json!({"ids": ["missing-entry"]}), "NOT_FOUND"),
        (
            "kb_get",
            json!({"kb": "nope", "ids": ["t-1"]}),
            "KB_NOT_FOUND",
        ),
        (
            "kb_patch",
            json!({"id": "t-1", "expect_hash": trunc_hash,
                   "ops": [{"op": "replace_body", "content": "x"}]}),
            "TRUNCATED_READ_WRITE_REFUSED",
        ),
        (
            "kb_patch",
            json!({"id": "t-1", "expect_hash": "blake3:00",
                   "ops": [{"op": "replace_body", "content": "x"}]}),
            "CONFLICT",
        ),
        ("kb_section", json!({"id": "t-1"}), "INVALID_ARGUMENT"),
        (
            "queue_act",
            json!({"action": "park", "id": "t-1"}),
            "INVALID_ARGUMENT",
        ),
        (
            "kb_meta_append",
            json!({"id": "t-1", "kind": "verification", "target": "entry", "note": "n"}),
            "VALIDATION_FAILED",
        ),
        (
            "kb_orient",
            json!({"claim_worker": "w1"}),
            "INVALID_ARGUMENT",
        ),
        (
            "kb_query",
            json!({"since": "not-a-date"}),
            "INVALID_ARGUMENT",
        ),
    ];
    for (tool, args, expect_code) in cases {
        let res = call(&mut sess, &kb_dir, &who, tool, args.clone());
        assert_eq!(res["result"]["isError"], true, "{tool} {args}: {res}");
        let text = res["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains(expect_code),
            "{tool} {args}: expected {expect_code}: {text}"
        );
        assert!(!leaks_cli(text), "{tool} {args} leaked CLI text: {text}");
    }
}

#[test]
fn kb_orient_claim_arguments_point_at_queue_act() {
    let tmp = TempDir::new().unwrap();
    let res = handle_mcp_message_with(
        tmp.path(),
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "kb_orient", "arguments": {"id": "x", "claim_worker": "w"}}})
        .to_string(),
        |_req: Request| panic!("kb_orient with claim_worker must be rejected before execution"),
    )
    .response
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    let text = res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("INVALID_ARGUMENT") && text.contains("queue_act"),
        "{text}"
    );
}

#[test]
fn tools_list_is_on_a_schema_diet_with_read_only_orient() {
    let tmp = TempDir::new().unwrap();
    let res = handle_mcp_message_with(
        tmp.path(),
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string(),
        |_req: Request| panic!("tools/list must not execute a request"),
    )
    .response
    .unwrap();
    let tools = res["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "ADR-0003 static cap");
    let size = serde_json::to_string(tools).unwrap().len();
    assert!(
        size < 20_000,
        "tools/list payload regressed to {size} bytes"
    );
    let find = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap();
    assert_eq!(
        find("kb_orient")["annotations"],
        json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false})
    );
    for (tool, hidden) in [
        ("kb_get", "id"),
        ("kb_query", "kbs"),
        ("kb_query", "tag"),
        ("kb_query", "entry_type"),
        ("kb_query", "meta_kind"),
        ("queue_inspect", "tag"),
        ("queue_inspect", "entry_type"),
        ("kb_orient", "claim_worker"),
    ] {
        let props = &find(tool)["inputSchema"]["properties"];
        assert!(props[hidden].is_null(), "{tool}.{hidden} advertised");
    }
    let patch_ops = find("kb_patch")["inputSchema"]["properties"]["ops"]["items"]["oneOf"]
        .as_array()
        .unwrap();
    assert_eq!(patch_ops.len(), 8);
    for branch in patch_ops {
        assert_eq!(branch["type"], "object", "{branch}");
        assert_eq!(branch["additionalProperties"], false, "{branch}");
    }
    for (tool, kept) in [
        ("kb_get", "ids"),
        ("kb_query", "tags"),
        ("kb_query", "entry_types"),
        ("kb_query", "meta_kinds"),
    ] {
        let props = &find(tool)["inputSchema"]["properties"];
        assert!(props[kept].is_object(), "{tool}.{kept} missing");
    }
}

#[test]
fn hidden_aliases_remain_accepted_and_outline_drops_duplicate_spans() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, engine) = setup_kb(tmp.path());
    let mut sess = engine.open_session().unwrap();
    let who = Principal::local("alias");
    let created = call(
        &mut sess,
        &kb_dir,
        &who,
        "kb_create",
        json!({"entry_type": "backlog_item", "id": "n-1", "title": "N", "tags": ["a"], "fields": {"kind": "feature", "status": "accepted"},
               "body": "## Findings\n\nPara one. ^p1\n"}),
    );
    assert_eq!(created["result"]["isError"], false, "{created}");

    for (tool, args) in [
        ("kb_get", json!({"id": "n-1"})),
        (
            "kb_query",
            json!({"kbs": ["proj"], "tag": "a", "entry_type": "backlog_item"}),
        ),
        (
            "kb_query",
            json!({"kb": "proj", "tags": ["a"], "entry_types": ["backlog_item"]}),
        ),
    ] {
        let res = call(&mut sess, &kb_dir, &who, tool, args.clone());
        assert_eq!(res["result"]["isError"], false, "{tool} {args}: {res}");
    }

    let plain = call(&mut sess, &kb_dir, &who, "kb_get", json!({"id": "n-1"}));
    assert!(
        plain["result"]["structuredContent"]["spans"].is_array(),
        "{plain}"
    );
    let outline = call(
        &mut sess,
        &kb_dir,
        &who,
        "kb_get",
        json!({"id": "n-1", "outline": true}),
    );
    let sc = &outline["result"]["structuredContent"];
    assert!(sc["outline"].is_object(), "{outline}");
    assert!(sc.get("spans").is_none(), "{outline}");

    let batch_outline = call(
        &mut sess,
        &kb_dir,
        &who,
        "kb_get",
        json!({"ids": ["n-1"], "outline": true}),
    );
    let bsc = &batch_outline["result"]["structuredContent"]["entries"];
    assert!(bsc[0]["outline"].is_object(), "{batch_outline}");
    assert!(bsc[0].get("spans").is_none(), "{batch_outline}");

    let query = call(&mut sess, &kb_dir, &who, "kb_query", json!({"kb": "proj"}));
    let text = query["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        !text.contains("blake3:") && !text.contains("sha256:"),
        "{text}"
    );
    assert!(
        query["result"]["structuredContent"]["hits"][0]["content_hash"]
            .as_str()
            .is_some_and(|h| h.starts_with("blake3:"))
    );
}
