//! `fes changes` on the CLI and as the MCP `queue_inspect` action `changes`.

use crate::common;

use common::{isolated_command, run_fes};
use serde_json::{json, Value};
use std::io::Write;
use std::process::Stdio;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn the_cli_reports_changes_and_resumes_from_its_cursor() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    std::fs::create_dir_all(&kb)?;
    let (code, _, err) = run_fes(&kb, &cache, &["init", ".", "--template", "notes"]);
    assert_eq!(code, 0, "{err}");
    run_fes(&kb, &cache, &["sync"]);
    let (code, _, err) = run_fes(
        &kb,
        &cache,
        &["create", "-t", "note", "--title", "One", "-b", "x"],
    );
    assert_eq!(code, 0, "{err}");

    let (code, out, err) = run_fes(&kb, &cache, &["changes", "--format", "json"]);
    assert_eq!(code, 0, "{err}");
    let first: Value = serde_json::from_str(&out)?;
    assert_eq!(first["changes"][0]["op"], "entry.created", "{first}");
    assert_eq!(first["entries"][0]["id"], "one", "{first}");
    let next = first["next"].as_str().ok_or("next")?.to_owned();

    std::fs::write(
        kb.join("hand.md"),
        "---\nid: hand\ntitle: Hand\ntype: note\n---\nx\n",
    )?;
    let (_, text, _) = run_fes(
        &kb,
        &cache,
        &["changes", "--since", &next, "--format", "text"],
    );
    assert!(text.contains("kb:hand  fs.changed by external"), "{text}");
    assert!(
        !text.contains("kb:one"),
        "the cursor skips what was already seen: {text}"
    );

    let (code, _, err) = run_fes(&kb, &cache, &["changes", "--since", "1h", "--git", "HEAD"]);
    assert_ne!(code, 0, "--since and --git are exclusive");
    assert!(
        err.contains("--git") || err.contains("cannot be used"),
        "{err}"
    );
    Ok(())
}

#[test]
fn mcp_queue_inspect_reads_the_change_feed() -> TestResult {
    let tmp = TempDir::new()?;
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    std::fs::create_dir_all(&kb)?;
    run_fes(&kb, &cache, &["init", ".", "--template", "notes"]);
    run_fes(&kb, &cache, &["sync"]);
    run_fes(
        &kb,
        &cache,
        &["create", "-t", "note", "--title", "One", "-b", "x"],
    );

    let mut child = isolated_command(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_DENY_DEFAULT_CACHE", "1")
        .arg("-C")
        .arg(&kb)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
        "name": "queue_inspect",
        "arguments": {"action": "changes", "since": "1h"}
    }});
    writeln!(child.stdin.as_mut().ok_or("stdin")?, "{call}")?;
    let out = child.wait_with_output()?;
    let resp: Value = serde_json::from_str(
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .ok_or("no MCP answer")?,
    )?;
    let content = &resp["result"]["structuredContent"];
    assert_eq!(content["changes"][0]["op"], "entry.created", "{resp}");
    assert!(
        content["next"].as_str().is_some_and(|n| n.contains(':')),
        "{resp}"
    );
    Ok(())
}
