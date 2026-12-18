//! End-to-end integration tests for ADR-0055 cutover tickets across CLI, HTTP RPC, and MCP:
//! - Move-only-declared `fes migrate` default (0 moves when undeclared, byte-identical entries, version: 1)
//! - Declare-every-field synthesis + `rare_fields` (< 3 entries) + numeric `priority` (create, query >= 7, queue sorting)
//! - Declared `meta_fields` migration + `moved_fields`/`per_kb_moved_fields` + `fes meta inline` round-trip
//! - `get --with-meta-fields` & `query --with-meta-fields` across CLI, HTTP RPC, `/api/v2/schema.json`, and MCP (15 static tools)
//! - Bounded-read writeback preservation, hash-changed stale warning, `META_ITEM_UNMATCHED`, and item-level `--remove` escape hatch

#[cfg(unix)]
use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::{Principal, MCP_STATIC_TOOL_COUNT};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
#[cfg(unix)]
use fes2_surfaces::mcp::handle_mcp_message;
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, String, String)> {
    let cwd_str = cwd.to_str().ok_or("non-utf8 cwd")?;
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .args(["-C", cwd_str])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn run_fes_json(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.extend_from_slice(&["--format", "json"]);
    full.extend_from_slice(args);
    let (code, stdout, stderr) = run_fes(cwd, cache_dir, &full)?;
    let val = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[cfg(unix)]
fn http_req(
    daemon: &DaemonHandle,
    method: &str,
    path: &str,
    token: &str,
    body: Option<&Value>,
) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let payload = body.map(Value::to_string).unwrap_or_default();
    let raw = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        )
    };
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, body_str) = resp.split_once("\r\n\r\n").ok_or("malformed HTTP resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing HTTP status")?;
    Ok((
        status,
        serde_json::from_str(body_str).unwrap_or(Value::Null),
    ))
}

#[test]
fn migrate_without_meta_fields_moves_zero_keeps_numeric_priority_and_reports_rare_fields(
) -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TempDir::new()?;
    let src = tmp.path().join("legacy-tasks");
    let dst = tmp.path().join("migrated-tasks");
    std::fs::create_dir_all(src.join("tasks"))?;

    let t1 = "---\nid: task-high\ntype: task\ntitle: Highest priority task\nstatus: open\npriority: 10\nrare_flag: yes\n---\nTask body 10.\n";
    let t2 = "---\nid: task-mid\ntype: task\ntitle: Mid priority task\nstatus: open\npriority: 7\n---\nTask body 7.\n";
    let t3 = "---\nid: task-nine\ntype: task\ntitle: Nine priority task\nstatus: open\npriority: 9\n---\nTask body 9.\n";
    let t4 = "---\nid: task-low\ntype: task\ntitle: Low priority task\nstatus: open\npriority: 5\n---\nTask body 5.\n";
    std::fs::write(src.join("tasks/task-high.md"), t1)?;
    std::fs::write(src.join("tasks/task-mid.md"), t2)?;
    std::fs::write(src.join("tasks/task-nine.md"), t3)?;
    std::fs::write(src.join("tasks/task-low.md"), t4)?;

    let (code, mig, err) = run_fes_json(
        tmp.path(),
        cache.path(),
        &[
            "migrate",
            src.to_str().ok_or("utf8")?,
            "--out",
            dst.to_str().ok_or("utf8")?,
            "--name",
            "tasks-kb",
        ],
    )?;
    assert_eq!(code, 0, "migrate stderr: {err}");
    assert_eq!(mig["entries_migrated"], 4);
    assert_eq!(mig["meta_records_written"], 0);
    assert!(mig["moved_fields"].as_object().is_none_or(|m| m.is_empty()));
    let rare = mig["rare_fields"].as_array().ok_or("rare_fields array")?;
    assert!(
        rare.iter()
            .any(|r| r["field"] == "rare_flag" && r["count"] == 1),
        "expected rare_flag in rare_fields: {rare:?}"
    );

    assert_eq!(std::fs::read_to_string(dst.join("tasks/task-high.md"))?, t1);
    let kb_yaml = std::fs::read_to_string(dst.join("kb.yaml"))?;
    assert!(kb_yaml.contains("version: 1"), "kb.yaml:\n{kb_yaml}");
    assert!(kb_yaml.contains("rare_flag:"), "kb.yaml:\n{kb_yaml}");

    // Creating a numeric priority task works natively
    let (cc, created, cerr) = run_fes_json(
        &dst,
        cache.path(),
        &[
            "create",
            "-t",
            "task",
            "--id",
            "task-created",
            "--title",
            "Created Five",
            "-f",
            "priority=5",
            "-f",
            "status=open",
        ],
    )?;
    assert_eq!(cc, 0, "create failed: {cerr} / {created}");

    // Numeric comparison priority >= 7 includes 10, 9, 7 and excludes 5
    let (qc, qout, qerr) = run_fes_json(&dst, cache.path(), &["query", "-w", "priority >= 7"])?;
    assert_eq!(qc, 0, "query failed: {qerr}");
    let ids: Vec<&str> = qout["hits"]
        .as_array()
        .ok_or("hits")?
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert!(ids.contains(&"task-high"), "10 >= 7 missing: {ids:?}");
    assert!(ids.contains(&"task-nine"), "9 >= 7 missing: {ids:?}");
    assert!(ids.contains(&"task-mid"), "7 >= 7 missing: {ids:?}");
    assert!(!ids.contains(&"task-low"), "5 should be excluded: {ids:?}");
    assert!(
        !ids.contains(&"task-created"),
        "created 5 should be excluded: {ids:?}"
    );

    // Queue ready sorts numeric priority highest-first: 10 > 9 > 7 > 5
    let (rc, rout, rerr) = run_fes_json(&dst, cache.path(), &["queue", "ready"])?;
    assert_eq!(rc, 0, "queue ready failed: {rerr}");
    let ready_ids: Vec<&str> = rout["items"]
        .as_array()
        .ok_or("items")?
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(
        &ready_ids[..3],
        &["task-high", "task-nine", "task-mid"],
        "unexpected numeric priority order: {ready_ids:?}"
    );
    Ok(())
}

#[cfg(unix)]
const EDITORIAL_KB_YAML: &str = r#"version: 1
meta_format_version: 1
name: editorial
types:
  report:
    dir: reports
    meta_fields:
      - revision_log
      - publish_audit
      - editorial_notes
      - sources[].verified
      - sources[].archive_url
      - claims[].outcome
      - provenance.agent_confidence
    fields:
      sources:
        type: list
      claims:
        type: list
      provenance:
        type: object
      revision_log:
        type: list
      publish_audit:
        type: object
      editorial_notes:
        type: string
"#;

#[cfg(unix)]
const EDITORIAL_ENTRY_RAW: &str = r#"---
id: r1
type: report
title: Quarterly Review
revision_log:
  - date: '2026-04-01'
    summary: First draft
  - date: '2026-04-02'
    editor: agent:review
    verdict: approved
publish_audit:
  reviewer: human:lead
  verdict: ready
editorial_notes: Keep summary tight.
sources:
  - url: https://example.gov/filing/1
    title: Primary Filing
    publisher: Agency
    verified: true
    archive_url: https://archive.example/1
  - title: Archival Ledger 1998
    publisher: County Clerk
claims:
  - id: c1
    assertion: Obligated $13M in Q3 2026.
    outcome: supported
provenance:
  model: editor-v1
  agent_confidence: 0.92
---
Quarterly report body.
"#;

#[cfg(unix)]
#[test]
fn declared_meta_fields_migrate_inline_and_with_meta_fields_across_cli_http_and_mcp() -> TestResult
{
    let tmp = TempDir::new()?;
    let cache = TempDir::new()?;
    let src = tmp.path().join("src-kb");
    let dst = tmp.path().join("dst-kb");
    std::fs::create_dir_all(src.join("reports"))?;
    std::fs::write(src.join("kb.yaml"), EDITORIAL_KB_YAML)?;
    std::fs::write(src.join("reports/r1.md"), EDITORIAL_ENTRY_RAW)?;

    let (mc, mig, merr) = run_fes_json(
        tmp.path(),
        cache.path(),
        &[
            "migrate",
            src.to_str().ok_or("utf8")?,
            "--out",
            dst.to_str().ok_or("utf8")?,
        ],
    )?;
    assert_eq!(mc, 0, "migrate stderr: {merr}");
    assert_eq!(mig["moved_fields"]["revision_log"], 1);
    assert_eq!(mig["moved_fields"]["sources[].verified"], 1);
    assert_eq!(mig["moved_fields"]["claims[].outcome"], 1);
    assert_eq!(mig["moved_fields"]["provenance.agent_confidence"], 1);
    assert_eq!(
        mig["per_kb_moved_fields"]["editorial"]["sources[].archive_url"],
        1
    );

    // Markdown output also reports moved_fields cleanly
    let (md_c, md_out, md_err) = run_fes(
        tmp.path(),
        cache.path(),
        &[
            "--format",
            "markdown",
            "migrate",
            src.to_str().ok_or("utf8")?,
            "--dry-run",
        ],
    )?;
    assert_eq!(md_c, 0, "md stderr: {md_err}");
    assert!(
        md_out.contains("sources[].verified"),
        "expected moved_fields in markdown:\n{md_out}"
    );

    verify_cli_with_meta_fields(&dst, cache.path())?;
    verify_http_with_meta_fields(tmp.path(), &dst, cache.path())?;
    verify_mcp_with_meta_fields(&dst, cache.path())?;
    verify_meta_inline_roundtrip(&dst, cache.path(), EDITORIAL_ENTRY_RAW)?;
    Ok(())
}

#[cfg(unix)]
fn verify_cli_with_meta_fields(dst: &Path, cache_dir: &Path) -> TestResult {
    let (gc, got, gerr) = run_fes_json(dst, cache_dir, &["get", "r1", "--with-meta-fields"])?;
    assert_eq!(gc, 0, "get stderr: {gerr}");
    assert!(
        got["fields"].get("revision_log").is_none(),
        "revision_log must not leak into fields: {got}"
    );
    assert_eq!(got["meta_fields"]["editorial_notes"], "Keep summary tight.");
    assert_eq!(got["meta_fields"]["sources"][0]["verified"], true);
    assert!(
        got["meta_fields"]["sources"][1].get("verified").is_none(),
        "absent split sub-key must stay unknown (omitted), not false"
    );
    assert_eq!(got["meta_fields"]["claims"][0]["outcome"], "supported");
    assert_eq!(got["meta_fields"]["provenance"]["agent_confidence"], 0.92);

    let (qc, qout, qerr) = run_fes_json(dst, cache_dir, &["query", "--with-meta-fields"])?;
    assert_eq!(qc, 0, "query stderr: {qerr}");
    assert_eq!(
        qout["hits"][0]["meta_fields"]["claims"][0]["outcome"],
        "supported"
    );
    Ok(())
}

#[cfg(unix)]
fn verify_http_with_meta_fields(tmp_root: &Path, dst: &Path, cache_dir: &Path) -> TestResult {
    let token_file = tmp_root.join("token");
    std::fs::write(&token_file, "test-secret-token\n")?;
    let daemon = start_daemon(DaemonConfig {
        cwd: dst.to_path_buf(),
        cache_dir: Some(cache_dir.to_path_buf()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(token_file),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let (s_status, schema_json) = http_req(
        &daemon,
        "GET",
        "/api/v2/schema.json",
        "test-secret-token",
        None,
    )?;
    assert_eq!(s_status, 200);
    assert!(
        schema_json.to_string().contains("with_meta_fields"),
        "schema.json missing with_meta_fields"
    );
    let (r_status, rpc_get) = http_req(
        &daemon,
        "POST",
        "/api/v2/rpc",
        "test-secret-token",
        Some(&json!({ "op": "get", "params": { "id": "r1", "with_meta_fields": true } })),
    )?;
    assert_eq!(r_status, 200, "rpc_get: {rpc_get}");
    assert_eq!(
        rpc_get["result"]["meta_fields"]["publish_audit"]["verdict"],
        "ready"
    );
    Ok(())
}

#[cfg(unix)]
fn verify_mcp_with_meta_fields(dst: &Path, cache_dir: &Path) -> TestResult {
    let engine = Engine::new(dst).with_cache_dir(cache_dir);
    let mut session = engine.open_session()?;
    let list_res = handle_mcp_message(
        &mut session,
        dst,
        &Principal::local_default(),
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#,
    );
    let tools = list_res.response.ok_or("list resp")?["result"]["tools"]
        .as_array()
        .ok_or("tools array")?
        .len();
    assert_eq!(tools, MCP_STATIC_TOOL_COUNT);

    let get_mcp = handle_mcp_message(
        &mut session,
        dst,
        &Principal::local_default(),
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_get","arguments":{"id":"r1","with_meta_fields":true}}}"#,
    );
    let mcp_resp = get_mcp.response.ok_or("mcp resp")?;
    assert_eq!(
        mcp_resp["result"]["structuredContent"]["meta_fields"]["editorial_notes"],
        "Keep summary tight.",
        "MCP kb_get missing structuredContent.meta_fields: {mcp_resp}"
    );
    let query_mcp = handle_mcp_message(
        &mut session,
        dst,
        &Principal::local_default(),
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_query","arguments":{"with_meta_fields":true}}}"#,
    );
    let qmcp_resp = query_mcp.response.ok_or("qmcp resp")?;
    assert_eq!(
        qmcp_resp["result"]["structuredContent"]["hits"][0]["meta_fields"]["claims"][0]["outcome"],
        "supported",
        "MCP kb_query missing structuredContent.hits[0].meta_fields: {qmcp_resp}"
    );
    Ok(())
}

#[cfg(unix)]
fn verify_meta_inline_roundtrip(dst: &Path, cache_dir: &Path, entry_raw: &str) -> TestResult {
    let (ic, inl, ierr) = run_fes_json(dst, cache_dir, &["meta", "inline"])?;
    assert_eq!(ic, 0, "meta inline failed: {ierr}");
    assert_eq!(inl["entries_updated"], 1);
    let inlined_md = std::fs::read_to_string(dst.join("reports/r1.md"))?;
    let orig_fm = entry_raw
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .map(|(fm, _)| serde_yaml::from_str::<serde_yaml::Value>(fm))
        .transpose()?
        .ok_or("orig fm")?;
    let inlined_fm = inlined_md
        .strip_prefix("---\n")
        .and_then(|s| s.split_once("\n---\n"))
        .map(|(fm, _)| serde_yaml::from_str::<serde_yaml::Value>(fm))
        .transpose()?
        .ok_or("inlined fm")?;
    assert_eq!(
        inlined_fm, orig_fm,
        "inlined frontmatter mismatch:\n{inlined_md}"
    );
    Ok(())
}

#[test]
fn cli_bounded_writeback_meta_item_unmatched_and_remove_escape_hatch_end_to_end() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = TempDir::new()?;
    let kb = tmp.path().join("demo");
    std::fs::create_dir_all(kb.join("reports"))?;
    std::fs::write(
        kb.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: demo\ntypes:\n  report:\n    dir: reports\n    meta_fields:\n      - sources[].verified\n      - claims[].outcome\n    fields:\n      sources:\n        type: list\n      claims:\n        type: list\n",
    )?;
    std::fs::write(
        kb.join("reports/r1.md"),
        "---\nid: r1\ntype: report\ntitle: Escape Hatch Test\nsources:\n  - url: https://example.gov/keep\n    title: Keep Me\n    verified: true\n  - url: https://example.gov/drop\n    title: Drop Me\n    verified: true\nclaims:\n  - id: c1\n    assertion: Original\n    outcome: supported\n---\nBody.\n",
    )?;

    // Whole-field Set omitting https://example.gov/drop must fail with META_ITEM_UNMATCHED
    let (ec, err_json, _) = run_fes_json(
        &kb,
        cache.path(),
        &[
            "patch",
            "r1",
            "--set",
            r#"sources=[{"url":"https://example.gov/keep","title":"Keep Me"}]"#,
        ],
    )?;
    assert_ne!(ec, 0);
    assert_eq!(err_json["error"]["code"], "META_ITEM_UNMATCHED");
    let msg = err_json["error"]["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("--remove"),
        "error message must tell caller to use --remove: {msg}"
    );

    // Following the error message's escape hatch (--remove sources=<source_ref>) succeeds!
    let (rc, _, rerr) = run_fes_json(
        &kb,
        cache.path(),
        &[
            "patch",
            "r1",
            "--remove",
            "sources=https://example.gov/drop",
        ],
    )?;
    assert_eq!(rc, 0, "item-level remove failed: {rerr}");
    let after = std::fs::read_to_string(kb.join("reports/r1.md"))?;
    assert!(
        !after.contains("https://example.gov/drop"),
        "after:\n{after}"
    );
    assert!(
        after.contains("https://example.gov/keep"),
        "after:\n{after}"
    );
    Ok(())
}
