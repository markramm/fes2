//! MCP replies must be valid for spec-following clients, partial where useful, and bounded.
#![allow(clippy::unwrap_used)]

use fes2::mcp::handle_mcp_message;
use fes2_engine::{Engine, EngineSession};
use fes2_model::Principal;
use serde_json::{json, Value};
use std::path::Path;
use tempfile::TempDir;

fn write_note(root: &Path, id: &str, body: &str) {
    std::fs::write(
        root.join(format!("{id}.md")),
        format!("---\nid: {id}\ntitle: Note {id}\ntype: note\n---\n\n{body}\n"),
    )
    .unwrap();
}

fn open(root: &Path, cache: &Path) -> EngineSession {
    Engine::new(root)
        .with_cache_dir(cache)
        .open_standalone_session()
        .unwrap()
}

fn call(sess: &mut EngineSession, root: &Path, tool: &str, args: &Value) -> Value {
    let raw = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": tool, "arguments": args}})
    .to_string();
    handle_mcp_message(sess, root, &Principal::local("t"), &raw)
        .response
        .unwrap()["result"]
        .clone()
}

fn text(res: &Value) -> &str {
    res["content"][0]["text"].as_str().unwrap()
}

fn seed() -> (TempDir, std::path::PathBuf, EngineSession) {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    std::fs::create_dir_all(&root).unwrap();
    write_note(&root, "a", "Alpha.");
    write_note(&root, "b", "Beta.");
    let sess = open(&root, &tmp.path().join("cache"));
    (tmp, root, sess)
}

#[test]
fn batch_get_structured_content_is_an_object() {
    let (_tmp, root, mut sess) = seed();
    let res = call(&mut sess, &root, "kb_get", &json!({"ids": ["a", "b"]}));
    assert_eq!(res["isError"], false);
    let sc = res["structuredContent"].as_object().unwrap();
    assert_eq!(sc["entries"].as_array().unwrap().len(), 2);
    assert!(!sc.contains_key("skipped"));
}

#[test]
fn batch_get_returns_found_entries_and_names_every_skipped_id() {
    let (_tmp, root, mut sess) = seed();
    let args = json!({"ids": ["nope-1", "a", "nope-2", "b"]});
    let res = call(&mut sess, &root, "kb_get", &args);
    assert_eq!(res["isError"], false, "{res}");
    let sc = &res["structuredContent"];
    let ids: Vec<_> = sc["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["id"])
        .collect();
    assert_eq!(ids, ["a", "b"]);
    let skipped = sc["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 2);
    assert_eq!(skipped[0]["id"], "nope-1");
    assert_eq!(skipped[1]["id"], "nope-2");
    assert_eq!(skipped[1]["error"]["code"], "NOT_FOUND");
    assert!(text(&res).contains("skipped nope-1") && text(&res).contains("skipped nope-2"));
}

#[test]
fn batch_get_with_nothing_found_is_an_error() {
    let (_tmp, root, mut sess) = seed();
    let res = call(
        &mut sess,
        &root,
        "kb_get",
        &json!({"ids": ["nope-1", "nope-2"]}),
    );
    assert_eq!(res["isError"], true);
    assert!(text(&res).contains("NOT_FOUND"));
}

#[test]
fn lint_defaults_to_a_bounded_reply_that_keeps_errors() {
    let (_tmp, root, mut sess) = seed();
    // 60 status warnings, all scanned before the one broken-link error.
    for i in 0..60 {
        std::fs::write(
            root.join(format!("n{i:02}.md")),
            format!("---\nid: n{i:02}\ntitle: N{i}\ntype: note\nstatus: verified\n---\n\nx\n"),
        )
        .unwrap();
    }
    write_note(&root, "z", "See [[gone]].");
    drop(sess);
    sess = open(&root, &root.join("../cache2"));

    let res = call(&mut sess, &root, "kb_lint", &json!({}));
    let sc = &res["structuredContent"];
    assert_eq!(sc["warning_count"], 60, "{sc}");
    assert_eq!(sc["error_count"], 1, "{sc}");
    let findings = sc["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 50);
    assert_eq!(sc["truncated"], true);
    assert_eq!(findings[0]["severity"], "error");
    assert!(text(&res).contains("showing 50 of 61"), "{}", text(&res));

    let all = call(&mut sess, &root, "kb_lint", &json!({"limit": 10_000}));
    assert_eq!(
        all["structuredContent"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        61
    );
}

/// A library of `names`, of which only those in `present` have a folder. A missing folder counts as
/// unreadable on every platform.
fn library(names: &[&str], present: &[&str]) -> (TempDir, EngineSession) {
    let tmp = TempDir::new().unwrap();
    let mut toml = "library = \"lib\"\n[kbs]\n".to_owned();
    for name in names {
        toml.push_str(&format!("{name} = \"{name}\"\n"));
    }
    std::fs::write(tmp.path().join(".fes2-library.toml"), toml).unwrap();
    for name in present {
        std::fs::create_dir(tmp.path().join(name)).unwrap();
        write_note(&tmp.path().join(name), "a", "Alpha.");
    }
    let sess = Engine::new(tmp.path())
        .with_cache_dir(tmp.path().join("cache"))
        .open_session()
        .unwrap();
    (tmp, sess)
}

#[test]
fn lint_text_names_every_unreadable_kb() {
    let (tmp, mut sess) = library(&["gone", "here", "lost"], &["here"]);
    for args in [json!({}), json!({"summary": true})] {
        let res = call(&mut sess, tmp.path(), "kb_lint", &args);
        assert_eq!(res["isError"], false, "{res}");
        assert!(text(&res).contains("unreadable=[gone, lost]"), "{res}");
        assert_eq!(res["structuredContent"]["checked_entries"], 1);
    }
}

#[test]
fn lint_is_an_error_when_no_kb_could_be_read() {
    let (tmp, mut sess) = library(&["gone", "lost"], &[]);
    let res = call(&mut sess, tmp.path(), "kb_lint", &json!({}));
    assert_eq!(res["isError"], true, "{res}");
    // The text of every MCP error is one error document.
    let err: Value = serde_json::from_str(text(&res)).unwrap();
    let report = &res["structuredContent"];
    assert_eq!(err["code"], report["unreadable_kbs"][0]["error_code"]);
    let message = err["message"].as_str().unwrap();
    assert!(message.contains("gone, lost"), "{message}");
    assert_eq!(report["checked_entries"], 0);
    assert_eq!(report["unreadable_kbs"].as_array().unwrap().len(), 2);
}
