//! What each surface answers when the file of the entry asked for could not be read.

use crate::common;

use common::{run_fes, run_fes_json};
use fes2::mcp::handle_mcp_message;
use fes2_engine::Engine;
use fes2_model::Principal;
use serde_json::{json, Value};
use std::path::PathBuf;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

/// `river` states a key twice, `reed` has a quote that is never closed and `lake` can be read.
fn setup() -> TestResult<(TempDir, PathBuf, PathBuf)> {
    let tmp = TempDir::new()?;
    let kb = tmp.path().join("water");
    std::fs::create_dir_all(&kb)?;
    std::fs::write(kb.join("kb.yaml"), "version: 2\nname: water\ntypes: {}\n")?;
    for (rel, front) in [
        ("a.md", "id: river\ntitle: A\ntitle: B\ntype: note\n"),
        ("b.md", "id: reed\ntitle: \"A\ntype: note\n"),
        ("lake.md", "id: lake\ntitle: Lake\ntype: note\n"),
    ] {
        std::fs::write(kb.join(rel), format!("---\n{front}---\n\nBody.\n"))?;
    }
    let cache = tmp.path().join("cache");
    Ok((tmp, kb, cache))
}

#[test]
fn get_and_orient_say_which_file_could_not_be_read_and_why() -> TestResult {
    let (_tmp, kb, cache) = setup()?;
    for command in ["get", "orient"] {
        let (code, _, stderr) = run_fes_json(&kb, &cache, &[command, "river"]);
        assert_eq!(code, 1, "{command}: {stderr}");
        let err: Value = serde_json::from_str(&stderr)?;
        assert_eq!(err["error"]["code"], "UNSAFE_YAML_CONSTRUCT", "{command}");
        assert_eq!(err["error"]["candidate_paths"], json!(["a.md"]));

        let (code, _, stderr) = run_fes_json(&kb, &cache, &[command, "reed"]);
        assert_eq!(code, 1, "{command}: {stderr}");
        let err: Value = serde_json::from_str(&stderr)?;
        assert_eq!(err["error"]["code"], "NOT_FOUND", "{command}");
        assert_eq!(err["error"]["candidate_paths"], json!(["b.md"]));
    }
    Ok(())
}

#[test]
fn a_batch_get_skips_the_unreadable_entries_and_returns_the_rest() -> TestResult {
    let (_tmp, kb, cache) = setup()?;
    let (code, stdout, stderr) = run_fes(&kb, &cache, &["get", "river", "lake", "reed", "--json"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(stdout.contains("\"id\": \"lake\""), "{stdout}");
    assert!(
        stderr.contains("a.md") && stderr.contains("b.md"),
        "{stderr}"
    );
    Ok(())
}

#[test]
fn an_mcp_batch_get_skips_the_unreadable_entries_and_returns_the_rest() -> TestResult {
    let (_tmp, kb, cache) = setup()?;
    let mut session = Engine::new(&kb)
        .with_cache_dir(&cache)
        .open_standalone_session()?;
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params":
        {"name": "kb_get", "arguments": {"ids": ["river", "lake", "reed"]}}});
    let caller = Principal::local("t");
    let reply = handle_mcp_message(&mut session, &kb, &caller, &call.to_string())
        .response
        .ok_or("no reply")?;
    let content = &reply["result"]["structuredContent"];
    assert_eq!(content["entries"][0]["id"], "lake", "{reply}");
    let skipped = &content["skipped"];
    assert_eq!(skipped[0]["id"], "river");
    assert_eq!(skipped[0]["error"]["code"], "UNSAFE_YAML_CONSTRUCT");
    assert_eq!(skipped[1]["id"], "reed");
    assert_eq!(skipped[1]["error"]["code"], "NOT_FOUND");
    Ok(())
}
