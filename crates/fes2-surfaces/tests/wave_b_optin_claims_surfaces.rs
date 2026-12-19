#![allow(clippy::unwrap_used)]
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

use fes2_model::MCP_STATIC_TOOL_COUNT;
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const KB_YAML: &str = r#"version: 2
name: editorial
meta_format_version: 1
types:
  event:
    default_path: "events/{id}.md"
    meta_fields:
      - claims[].outcome
      - claims[].read
      - claims[].verified_by
    fields:
      status: { type: select, options: [draft, review, published], default: draft }
      priority: { type: number }
      claims: { type: list, detail: true }
      sources: { type: list, detail: true }
"#;

const EVENT_MD: &str = r#"---
id: ev-1
title: Municipal Audit Event
type: event
status: review
priority: 8
claims:
  - id: c1
    type: amount
    value: "Obligated $13M in Q3 2026"
    url: https://example.gov/doc-1
    read: fetched
    outcome: verified
    verified_by: alice
  - id: c2
    type: date
    value: "Signed 2026-07-15"
    url: https://example.gov/doc-2
    read: pending
    outcome: unconfirmed
sources:
  - url: https://example.gov/doc-1
    title: Doc 1
---
# Body

Audit summary paragraph.
"#;

struct Fixture {
    _tmp: TempDir,
    kb_dir: PathBuf,
    cache_dir: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let kb_dir = tmp.path().join("editorial");
        let cache_dir = tmp.path().join("cache");
        std::fs::create_dir_all(kb_dir.join("events"))?;
        std::fs::write(kb_dir.join("kb.yaml"), KB_YAML)?;
        std::fs::write(kb_dir.join("events/ev-1.md"), EVENT_MD)?;
        let fx = Self {
            _tmp: tmp,
            kb_dir,
            cache_dir,
        };
        let (mc, _, merr) = fx.run_cli(&["migrate", ".", "--in-place", "--force"])?;
        assert_eq!(mc, 0, "migrate failed: {merr}");
        let (sc, _, serr) = fx.run_cli(&["sync"])?;
        assert_eq!(sc, 0, "sync failed: {serr}");
        Ok(fx)
    }

    fn run_cli(&self, args: &[&str]) -> TestResult<(i32, String, String)> {
        let out = Command::new(env!("CARGO_BIN_EXE_fes"))
            .env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .args(["-C", self.kb_dir.to_str().unwrap()])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()?;
        Ok((
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ))
    }

    fn run_mcp_batch(&self, requests: &[Value]) -> TestResult<Vec<Value>> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
            .env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .args(["-C", self.kb_dir.to_str().unwrap(), "mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        {
            let sin = child.stdin.as_mut().ok_or("missing stdin")?;
            for r in requests {
                writeln!(sin, "{r}")?;
            }
        }
        let out = child.wait_with_output()?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "mcp stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect())
    }

    #[cfg(unix)]
    fn daemon(&self) -> TestResult<DaemonHandle> {
        Ok(start_daemon(DaemonConfig {
            cwd: self.kb_dir.clone(),
            cache_dir: Some(self.cache_dir.clone()),
            bind: "127.0.0.1:0".into(),
            socket: None,
            token_file: Some(self.kb_dir.join("serve.token")),
            sync_interval_ms: 60_000,
            authorizer: None,
        })?)
    }
}

#[cfg(unix)]
fn post_rpc(daemon: &DaemonHandle, req: &Value) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let payload = req.to_string();
    let raw = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        daemon.token(),
        payload.len()
    );
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, body) = resp.split_once("\r\n\r\n").ok_or("malformed HTTP resp")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing HTTP status")?;
    Ok((status, serde_json::from_str(body)?))
}

#[test]
fn cli_get_optin_include_fields_and_formats() -> TestResult {
    let fx = Fixture::new()?;

    // Default JSON get omits claims, sources, meta_tail and reports omitted.
    let (c, out, err) = fx.run_cli(&["get", "ev-1", "--json"])?;
    assert_eq!(c, 0, "stderr={err}");
    let v: Value = serde_json::from_str(&out)?;
    assert!(v["fields"].get("claims").is_none());
    assert!(v["fields"].get("sources").is_none());
    assert!(v.get("meta_tail").is_none());
    assert_eq!(v["omitted"], json!(["claims", "sources", "meta_tail"]));

    // Default Text and Markdown show one-line omitted note.
    let (tc, tout, _) = fx.run_cli(&["get", "ev-1", "--format", "text"])?;
    assert_eq!(tc, 0);
    assert!(
        tout.contains("omitted: claims, sources, meta_tail"),
        "{tout}"
    );
    assert!(!tout.contains("meta_tail ("), "{tout}");

    let (mc, mout, _) = fx.run_cli(&["get", "ev-1", "--format", "markdown"])?;
    assert_eq!(mc, 0);
    assert!(
        mout.contains("omitted: claims, sources, meta_tail"),
        "{mout}"
    );

    // --include claims,meta includes them across JSON & Text.
    let (ic, iout, _) = fx.run_cli(&["get", "ev-1", "--include", "claims,meta", "--json"])?;
    assert_eq!(ic, 0);
    let iv: Value = serde_json::from_str(&iout)?;
    assert!(iv["fields"]["claims"].is_array());
    assert!(iv["meta_tail"].as_array().is_some_and(|a| !a.is_empty()));
    assert_eq!(iv["omitted"], json!(["sources"]));

    let (itc, itout, _) = fx.run_cli(&["get", "ev-1", "--include", "meta", "--format", "text"])?;
    assert_eq!(itc, 0);
    assert!(itout.contains("meta_tail ("), "{itout}");
    assert!(itout.contains("omitted: claims, sources"), "{itout}");

    // --fields works across all 5 formats: json, jsonl, yaml, markdown, text.
    let (fj_c, fj_out, _) =
        fx.run_cli(&["get", "ev-1", "--fields", "status,priority", "--json"])?;
    assert_eq!(fj_c, 0);
    let fj: Value = serde_json::from_str(&fj_out)?;
    assert_eq!(fj["fields"], json!({"status": "review", "priority": 8}));

    let (fl_c, fl_out, _) =
        fx.run_cli(&["get", "ev-1", "--fields", "status,priority", "--jsonl"])?;
    assert_eq!(fl_c, 0);
    let fl: Value = serde_json::from_str(fl_out.trim())?;
    assert_eq!(fl["fields"], json!({"status": "review", "priority": 8}));

    let (fy_c, fy_out, _) = fx.run_cli(&[
        "get",
        "ev-1",
        "--fields",
        "status,priority",
        "--format",
        "yaml",
    ])?;
    assert_eq!(fy_c, 0);
    let fy: Value = fes2_model::yaml::from_str(&fy_out)?;
    assert_eq!(fy["fields"], json!({"status": "review", "priority": 8}));

    let (ft_c, ft_out, _) = fx.run_cli(&[
        "get",
        "ev-1",
        "--fields",
        "title,priority",
        "--format",
        "text",
    ])?;
    assert_eq!(ft_c, 0);
    assert!(
        ft_out.contains("fields: priority=8, title=\"Municipal Audit Event\""),
        "{ft_out}"
    );

    let (fm_c, fm_out, _) = fx.run_cli(&[
        "get",
        "ev-1",
        "--fields",
        "title,priority",
        "--format",
        "markdown",
    ])?;
    assert_eq!(fm_c, 0);
    assert!(
        fm_out.contains("`priority=8`") && fm_out.contains("`title=\"Municipal Audit Event\"`"),
        "{fm_out}"
    );

    // Conflicting --fields + --no-fields fails cleanly with INVALID_ARGUMENT (exit 2).
    let (ec, _, eerr) =
        fx.run_cli(&["get", "ev-1", "--fields", "status", "--no-fields", "--json"])?;
    assert_eq!(ec, 2, "stderr={eerr}");
    let ev: Value = serde_json::from_str(&eerr)?;
    assert_eq!(ev["error"]["code"], "INVALID_ARGUMENT");
    Ok(())
}

#[test]
fn cli_claims_subcommand_filters_and_renders_formats() -> TestResult {
    let fx = Fixture::new()?;

    let (c, out, err) = fx.run_cli(&["claims", "ev-1", "--json"])?;
    assert_eq!(c, 0, "stderr={err}");
    let v: Value = serde_json::from_str(&out)?;
    assert_eq!(v["total_claims"], 2);
    assert_eq!(v["matched_claims"], 2);
    assert_eq!(v["claims"][0]["id"], "c1");
    assert_eq!(v["claims"][0]["verification"]["outcome"], "verified");
    assert_eq!(v["claims"][0]["verification"]["verifier"], "alice");
    assert_eq!(v["claims"][0]["verification"]["stale"], false);
    assert!(v["claims"][0]["verification"]["record_id"].is_string());

    let (fc, fout, _) = fx.run_cli(&[
        "claims",
        "ev-1",
        "--outcome",
        "verified",
        "--read",
        "fetched",
        "--type",
        "amount",
        "--json",
    ])?;
    assert_eq!(fc, 0);
    let fv: Value = serde_json::from_str(&fout)?;
    assert_eq!(fv["matched_claims"], 1);
    assert_eq!(fv["claims"][0]["id"], "c1");

    let (lc, lout, _) = fx.run_cli(&["claims", "ev-1", "--jsonl"])?;
    assert_eq!(lc, 0);
    assert_eq!(lout.lines().count(), 2);

    let (tc, tout, _) = fx.run_cli(&["claims", "ev-1", "--format", "text"])?;
    assert_eq!(tc, 0);
    assert!(
        tout.contains("claims=2/2") && tout.contains("outcome=verified"),
        "{tout}"
    );

    let (mc, mout, _) = fx.run_cli(&["claims", "ev-1", "--format", "markdown"])?;
    assert_eq!(mc, 0);
    assert!(
        mout.contains("## Claims: `editorial:ev-1`") && mout.contains("| c1 |"),
        "{mout}"
    );

    let (ic, iout, _) = fx.run_cli(&["claims", "ev-1", "--ids"])?;
    assert_eq!(ic, 0);
    assert_eq!(iout.trim(), "c1\nc2");
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_rpc_and_mcp_15_tool_invariant_for_get_and_claims() -> TestResult {
    let fx = Fixture::new()?;
    let daemon = fx.daemon()?;

    // HTTP RPC: get with default, include, fields, conflict; plus op: "claims".
    let (s1, r1) = post_rpc(&daemon, &json!({"op": "get", "params": {"id": "ev-1"}}))?;
    assert_eq!(s1, 200);
    assert_eq!(r1["ok"], true);
    assert!(r1["result"]["fields"].get("claims").is_none());
    assert_eq!(
        r1["result"]["omitted"],
        json!(["claims", "sources", "meta_tail"])
    );

    let (s2, r2) = post_rpc(
        &daemon,
        &json!({"op": "get", "params": {"id": "ev-1", "include": ["claims", "meta"]}}),
    )?;
    assert_eq!(s2, 200);
    assert!(r2["result"]["fields"]["claims"].is_array());
    assert!(r2["result"]["meta_tail"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));

    let (s3, r3) = post_rpc(
        &daemon,
        &json!({"op": "get", "params": {"id": "ev-1", "include_fields": false, "fields": ["status"]}}),
    )?;
    assert_eq!(s3, 200);
    assert_eq!(r3["ok"], false);
    assert_eq!(r3["error"]["code"], "INVALID_ARGUMENT");

    let (s4, r4) = post_rpc(
        &daemon,
        &json!({"op": "claims", "params": {"id": "ev-1", "outcome": "verified", "type": "amount"}}),
    )?;
    assert_eq!(s4, 200);
    assert_eq!(r4["ok"], true);
    assert_eq!(r4["kind"], "claims");
    assert_eq!(r4["result"]["matched_claims"], 1);
    assert_eq!(r4["result"]["claims"][0]["id"], "c1");

    daemon.shutdown();

    // MCP: verify 15-tool invariant + kb_get include/fields + kb_meta_list default & view="claims".
    let resps = fx.run_mcp_batch(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "kb_get",
            "arguments": {"id": "ev-1"}
        }}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
            "name": "kb_get",
            "arguments": {"id": "ev-1", "include": ["claims", "meta"], "fields": ["status", "claims"]}
        }}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
            "name": "kb_get",
            "arguments": {"id": "ev-1", "include_fields": false, "fields": ["status"]}
        }}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
            "name": "kb_meta_list",
            "arguments": {"id": "ev-1"}
        }}),
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {
            "name": "kb_meta_list",
            "arguments": {"id": "ev-1", "view": "claims", "claim_outcome": "verified", "claim_read": "fetched", "claim_type": "amount"}
        }}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {
            "name": "kb_meta_list",
            "arguments": {"id": "ev-1", "view": "meta", "claim_outcome": "verified"}
        }}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {
            "name": "kb_meta_list",
            "arguments": {"id": "ev-1", "view": "claims", "kind": "verification"}
        }}),
    ])?;

    let tools = resps[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), MCP_STATIC_TOOL_COUNT);

    // #2: default kb_get omits detail fields & meta_tail
    let g_def = &resps[1]["result"]["structuredContent"];
    assert!(g_def["fields"].get("claims").is_none());
    assert_eq!(g_def["omitted"], json!(["claims", "sources", "meta_tail"]));

    // #3: kb_get with include + fields
    let g_inc = &resps[2]["result"]["structuredContent"];
    assert_eq!(g_inc["fields"]["status"], "review");
    assert!(g_inc["fields"]["claims"].is_array());
    assert!(g_inc["meta_tail"].as_array().is_some_and(|a| !a.is_empty()));

    // #4: conflicting include_fields=false + fields
    assert_eq!(resps[3]["result"]["isError"], true);
    let err4: Value =
        serde_json::from_str(resps[3]["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(err4["code"], "INVALID_ARGUMENT");

    // #5: default kb_meta_list unchanged (returns MetaOutcome with records)
    let m_def = &resps[4]["result"]["structuredContent"];
    assert!(m_def["records"].as_array().is_some_and(|a| !a.is_empty()));

    // #6: kb_meta_list view="claims" returns ClaimsOutcome
    let c_mcp = &resps[5]["result"]["structuredContent"];
    assert_eq!(c_mcp["total_claims"], 2);
    assert_eq!(c_mcp["matched_claims"], 1);
    assert_eq!(c_mcp["claims"][0]["id"], "c1");
    assert_eq!(c_mcp["claims"][0]["verification"]["outcome"], "verified");

    // #7: claim_outcome with view="meta" rejected
    assert_eq!(resps[6]["result"]["isError"], true);
    let err7: Value =
        serde_json::from_str(resps[6]["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(err7["code"], "INVALID_ARGUMENT");

    // #8: kind with view="claims" rejected
    assert_eq!(resps[7]["result"]["isError"], true);
    let err8: Value =
        serde_json::from_str(resps[7]["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(err8["code"], "INVALID_ARGUMENT");
    Ok(())
}
