// Every test here starts the daemon, which is Unix-only (token generation,
// the HTTP test stream and the Unix socket).
#![cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, Value, String), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_FORMAT", "json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let val = serde_json::from_str(&stdout).unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

fn http_rpc(daemon: &DaemonHandle, body_json: &Value) -> Result<(u16, Value), String> {
    let token = daemon.token();
    let addr = daemon.http_addr();
    let body = serde_json::to_string(body_json).map_err(|e| e.to_string())?;
    let req = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = daemon.open_http_pair_stream().map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(req.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut resp = String::new();
    stream
        .read_to_string(&mut resp)
        .map_err(|e| e.to_string())?;
    let (hdrs, body_str) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("bad HTTP status")?;
    let json: Value = serde_json::from_str(body_str).map_err(|e| format!("{e}: {body_str}"))?;
    Ok((status, json))
}

fn setup_grants_kb(tmp: &Path) -> Result<std::path::PathBuf, String> {
    let kb_dir = tmp.join("grants");
    std::fs::create_dir_all(&kb_dir).map_err(|e| e.to_string())?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: grants
types:
  grant:
    protocols:
      temporal: { start: start_date, end: end_date }
      locatable: { lat: lat, lon: lon, country: country }
      quantifiable:
        entries:
          - { slot: ceiling, value: ceiling, unit: currency, kind: ceiling }
          - { slot: per_diem, value: per_diem, unit: currency, kind: per_diem }
    fields:
      start_date: { type: text }
      end_date: { type: text }
      lat: { type: number }
      lon: { type: number }
      country: { type: text }
      currency: { type: text }
      ceiling: { type: number }
      per_diem: { type: number }
"#,
    )
    .map_err(|e| e.to_string())?;
    // g-false has huge ceiling (500000) but tiny per_diem (40)
    std::fs::write(
        kb_dir.join("g-false.md"),
        "---\nid: g-false\ntitle: False Positive Trap\ntype: grant\nstart_date: 2025-02-01\nlat: 40.71\nlon: -74.00\ncountry: US\ncurrency: USD\nceiling: 500000\nper_diem: 40\n---\n\nTrap.\n",
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        kb_dir.join("g-hit1.md"),
        "---\nid: g-hit1\ntitle: Hit One\ntype: grant\nstart_date: 2025-03-01\nlat: 40.72\nlon: -74.01\ncountry: US\ncurrency: USD\nceiling: 25000\nper_diem: 150\n---\n\nHit 1.\n",
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(
        kb_dir.join("g-hit2.md"),
        "---\nid: g-hit2\ntitle: Hit Two\ntype: grant\nstart_date: 2025-04-01\nlat: 40.73\nlon: -74.02\ncountry: US\ncurrency: USD\nceiling: 75000\nper_diem: 200\n---\n\nHit 2.\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(kb_dir)
}

#[test]
fn cli_mcp_and_http_rpc_share_where_clause_correlation_and_aggregations() -> Result<(), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let kb_dir = setup_grants_kb(tmp.path())?;

    // 1. CLI parity (per_diem correlation + temporal.overlaps + locatable.within + --sort)
    let (code, cli_val, err) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "quantifiable.kind=per_diem",
            "--where",
            "quantifiable.value>=100",
            "--where",
            "temporal.overlaps=2025",
            "--where",
            "locatable.within=40.72,-74.01,10km",
            "--sort",
            "-quantifiable.per_diem.value",
        ],
    )?;
    assert_eq!(code, 0, "stderr: {err}");
    assert_eq!(cli_val["total"], 2, "cli_val={cli_val:?}");
    assert_eq!(cli_val["hits"][0]["id"], "g-hit2");
    assert_eq!(cli_val["hits"][1]["id"], "g-hit1");
    // Aggregations exclude non-summable per_diem rows matched by quantifiable.kind=per_diem
    assert!(cli_val.get("aggregations").is_none());

    // CLI aggregation query over summable ceiling rows
    let (code2, cli_agg, err2) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "quantifiable.kind=ceiling",
            "--where",
            "quantifiable.value<=100000",
            "--sort",
            "-quantifiable.value",
        ],
    )?;
    assert_eq!(code2, 0, "stderr: {err2}");
    assert_eq!(cli_agg["total"], 2);
    assert_eq!(
        cli_agg["aggregations"]["USD:ceiling"]["sum_micros"],
        100_000_000_000i64
    );
    assert_eq!(cli_agg["aggregations"]["USD:ceiling"]["entry_count"], 2);

    // 2. Start daemon for HTTP /api/v2/rpc parity (structured object + string + legacy tuple)
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .map_err(|e| format!("start_daemon: {e}"))?;

    let rpc_obj = json!({
        "op": "query",
        "params": {
            "where_clauses": [
                { "target": "quantifiable.kind", "op": "eq", "value": "ceiling" },
                { "target": "quantifiable.value", "op": "lte", "value": "100000" }
            ],
            "sort": "-quantifiable.value"
        }
    });
    let (st1, env1) = http_rpc(&daemon, &rpc_obj)?;
    assert_eq!(st1, 200, "env1={env1:?}");
    let res1 = &env1["result"];
    assert_eq!(res1["total"], 2);
    assert_eq!(res1["hits"][0]["id"], "g-hit2");
    assert_eq!(
        res1["aggregations"]["USD:ceiling"]["sum_micros"],
        100_000_000_000i64
    );

    let rpc_legacy = json!({
        "op": "query",
        "params": {
            "where_clauses": [
                ["quantifiable.kind", "ceiling"],
                ["quantifiable.value", "<=100000"]
            ],
            "sort": "-quantifiable.value"
        }
    });
    let (st2, env2) = http_rpc(&daemon, &rpc_legacy)?;
    assert_eq!(st2, 200, "env2={env2:?}");
    let res2 = &env2["result"];
    assert_eq!(res2["total"], res1["total"]);
    assert_eq!(res2["aggregations"], res1["aggregations"]);

    verify_mcp_parity(&kb_dir)?;
    Ok(())
}

fn verify_mcp_parity(kb_dir: &Path) -> Result<(), String> {
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env(
            "FES2_CACHE_DIR",
            kb_dir.parent().unwrap_or(kb_dir).join("cache"),
        )
        .arg("-C")
        .arg(kb_dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    {
        let mut sin = mcp.stdin.take().ok_or("mcp stdin")?;
        let init_msg = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let call_msg = json!({
            "jsonrpc":"2.0",
            "id":2,
            "method":"tools/call",
            "params":{
                "name":"kb_query",
                "arguments":{
                    "where":[
                        {"target":"quantifiable.kind","op":"eq","value":"ceiling"},
                        "quantifiable.value<=100000"
                    ],
                    "sort":"-quantifiable.value"
                }
            }
        });
        writeln!(sin, "{init_msg}\n{call_msg}").map_err(|e| e.to_string())?;
    }
    let out_mcp = mcp.wait_with_output().map_err(|e| e.to_string())?;
    let mut lines = BufReader::new(out_mcp.stdout.as_slice()).lines();
    let _init_resp = lines.next();
    let call_line = lines
        .next()
        .transpose()
        .map_err(|e| e.to_string())?
        .ok_or("missing MCP call response")?;
    let mcp_json: Value = serde_json::from_str(&call_line).map_err(|e| e.to_string())?;
    let structured = &mcp_json["result"]["structuredContent"];
    assert_eq!(structured["total"], 2);
    assert_eq!(structured["hits"][0]["id"], "g-hit2");
    assert_eq!(
        structured["aggregations"]["USD:ceiling"]["sum_micros"],
        100_000_000_000i64
    );
    Ok(())
}

fn run_fes_text(cwd: &Path, args: &[&str]) -> Result<(i32, String, String), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .arg("--format")
        .arg("text")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    Ok((code, stdout, stderr))
}

fn setup_edge_kb(tmp: &Path) -> Result<std::path::PathBuf, String> {
    let kb_dir = tmp.join("edge");
    std::fs::create_dir_all(&kb_dir).map_err(|e| e.to_string())?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        r#"version: 2
name: edge
relations:
  sources: { inverse: cited_by, epistemic_role: supports }
types:
  grant:
    protocols:
      temporal: { start: start_date, end: end_date }
      locatable: { lat: lat, lon: lon }
      quantifiable:
        entries:
          - { slot: ceiling, value: ceiling, unit: currency, kind: ceiling }
      synthesizing: { spokes: sources }
    fields:
      start_date: { type: text }
      end_date: { type: text }
      lat: { type: number }
      lon: { type: number }
      currency: { type: text }
      ceiling: { type: number }
      sources: { type: ref_list }
"#,
    )
    .map_err(|e| e.to_string())?;

    let g1_md = "---\nid: g-1\ntitle: Grant One\ntype: grant\nstart_date: 2024-05-01\nend_date: 2024-12-15\nlat: 40.7128\nlon: -74.006\ncurrency: USD\nceiling: 25000\nsources: [\"ref:src-1\"]\n---\n\nGrant 1.\n";
    let g2_md = "---\nid: g-2\ntitle: Grant Two\ntype: grant\nstart_date: 2025-02-01\nlat: 40.7200\nlon: -74.006\ncurrency: EUR\nceiling: 200\nsources: [\"edge:src-2\"]\n---\n\nGrant 2.\n";
    std::fs::write(kb_dir.join("g-1.md"), g1_md).map_err(|e| e.to_string())?;
    std::fs::write(kb_dir.join("g-2.md"), g2_md).map_err(|e| e.to_string())?;

    // Verify g-1 via CLI `fes meta verify` so verifiable.state=fresh / verdict / as_of exist
    let (mcode, _mval, merr) = run_fes(
        &kb_dir,
        &[
            "meta",
            "verify",
            "g-1",
            "--author",
            "auditor",
            "--target",
            "entry",
            "--verdict",
            "verified",
            "--source",
            "usaspending",
            "--source-tier",
            "1A",
            "--as-of",
            "2025-02-15",
            "--note",
            "ok",
        ],
    )?;
    assert_eq!(mcode, 0, "meta verify failed: {merr}");
    Ok(kb_dir)
}

#[test]
fn cli_text_agg_rendering_group_by_and_protocol_edge_filters() -> Result<(), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let kb_dir = setup_edge_kb(tmp.path())?;

    // 1. `fes query --format text` renders `agg[...]` lines per (unit, kind)
    let (tcode, t_out, terr) = run_fes_text(&kb_dir, &["query", "--type", "grant"])?;
    assert_eq!(tcode, 0, "stderr: {terr}");
    assert!(
        t_out.contains(
            "agg[EUR:ceiling]: sum=200.00 avg=200.00 min=200.00 max=200.00 (n=1, entries=1)"
        ),
        "t_out:\n{t_out}"
    );
    assert!(
        t_out.contains("agg[USD:ceiling]: sum=25000.00 avg=25000.00 min=25000.00 max=25000.00 (n=1, entries=1)"),
        "t_out:\n{t_out}"
    );

    // 2. `--group-by verifiable.state` & `--group-by quantifiable.unit`
    let (gcode1, g_verif, gerr1) = run_fes(
        &kb_dir,
        &["query", "--type", "grant", "--group-by", "verifiable.state"],
    )?;
    assert_eq!(gcode1, 0, "stderr: {gerr1}");
    assert_eq!(g_verif["facets"]["verifiable.state"][0]["value"], "(unset)");
    assert_eq!(g_verif["facets"]["verifiable.state"][0]["count"], 1);
    assert_eq!(g_verif["facets"]["verifiable.state"][1]["value"], "fresh");
    assert_eq!(g_verif["facets"]["verifiable.state"][1]["count"], 1);

    let (gcode2, g_unit, gerr2) = run_fes(
        &kb_dir,
        &[
            "query",
            "--type",
            "grant",
            "--group-by",
            "quantifiable.unit",
        ],
    )?;
    assert_eq!(gcode2, 0, "stderr: {gerr2}");
    let units = g_unit["facets"]["quantifiable.unit"]
        .as_array()
        .ok_or("unit facets")?;
    assert_eq!(units.len(), 2);

    // 3. CLI edge filters: open-ended temporal, m/mi/bare within + multi-within, spoke=kb:id, verifiable.verdict/as_of
    let (c3, v3, e3) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "temporal.overlaps=..2024-12-31",
            "--where",
            "locatable.within=40.7130,-74.006,100m",
            "--where",
            "locatable.within=40.7128,-74.006,1mi",
            "--where",
            "synthesizing.spoke=ref:src-1",
            "--where",
            "verifiable.verdict=verified",
            "--where",
            "verifiable.as_of>=2025-02-01",
        ],
    )?;
    assert_eq!(c3, 0, "stderr: {e3}");
    assert_eq!(v3["total"], 1, "v3={v3:?}");
    assert_eq!(v3["hits"][0]["id"], "g-1");

    let (c4, v4, e4) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "temporal.overlaps=2025-01-01..",
            "--where",
            "locatable.within=40.7200,-74.006,1",
        ],
    )?;
    assert_eq!(c4, 0, "stderr: {e4}");
    assert_eq!(v4["total"], 1, "v4={v4:?}");
    assert_eq!(v4["hits"][0]["id"], "g-2");

    // 4. HTTP `/api/v2/rpc` `"where"` alias matches `"where_clauses"` identically
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("edge-serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .map_err(|e| format!("start_daemon: {e}"))?;
    let rpc_where_alias = json!({
        "op": "query",
        "params": {
            "where": ["temporal.overlaps=2025-01-01.."]
        }
    });
    let (st, env) = http_rpc(&daemon, &rpc_where_alias)?;
    assert_eq!(st, 200, "env={env:?}");
    assert_eq!(env["result"]["total"], 1);
    assert_eq!(env["result"]["hits"][0]["id"], "g-2");
    Ok(())
}
