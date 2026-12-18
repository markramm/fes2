// The test drives the daemon over `DaemonHandle::open_http_pair_stream`,
// which is Unix-only.
#![cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, Value), Box<dyn std::error::Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .arg("--json")
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let raw = if out.stdout.is_empty() {
        &out.stderr
    } else {
        &out.stdout
    };
    let parsed: Value = serde_json::from_slice(raw)?;
    Ok((code, parsed))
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

fn setup_surfaces_graph_kb() -> Result<TempDir, Box<dyn std::error::Error>> {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("gkb");
    std::fs::create_dir_all(&kb_dir)?;
    let yaml = r#"version: 2
name: gkb
relations:
  parent_org: { inverse: child_orgs, topology: tree, parent: dst }
  dep: { inverse: dep_by, topology: dag }
types:
  org:
    fields:
      parent_org: { type: ref, target_types: [org], inverse: child_orgs }
      dep: { type: ref_list, target_types: [org], inverse: dep_by }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml)?;
    std::fs::write(
        kb_dir.join("hq.md"),
        "---\nid: hq\ntitle: HQ\ntype: org\n---\n\nHQ.\n",
    )?;
    std::fs::write(
        kb_dir.join("div.md"),
        "---\nid: div\ntitle: Div\ntype: org\nparent_org: hq\n---\n\nDiv.\n",
    )?;
    std::fs::write(
        kb_dir.join("unit.md"),
        "---\nid: unit\ntitle: Unit\ntype: org\nparent_org: div\ndep: [cyc]\n---\n\nUnit.\n",
    )?;
    std::fs::write(
        kb_dir.join("cyc.md"),
        "---\nid: cyc\ntitle: Cyc\ntype: org\ndep: [unit]\n---\n\nCyc.\n",
    )?;
    Ok(tmp)
}

fn verify_mcp_cycles(kb_dir: &Path) -> TestResult {
    let mut mcp = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env(
            "FES2_CACHE_DIR",
            kb_dir.parent().unwrap_or(kb_dir).join("cache"),
        )
        .args(["-C", kb_dir.to_str().ok_or("utf8")?, "mcp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let stdin = mcp.stdin.as_mut().ok_or("stdin")?;
        let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let call = json!({
            "jsonrpc":"2.0",
            "id":2,
            "method":"tools/call",
            "params":{
                "name":"kb_query",
                "arguments":{
                    "where":["graph.cycles(dep)=true"],
                    "sort":"id:asc"
                }
            }
        });
        writeln!(stdin, "{init}\n{call}")?;
    }
    let out_mcp = mcp.wait_with_output()?;
    let mut lines = BufReader::new(out_mcp.stdout.as_slice()).lines();
    let _init_resp = lines.next();
    let call_line = lines.next().transpose()?.ok_or("missing mcp call line")?;
    let mcp_res: Value = serde_json::from_str(&call_line)?;
    let mcp_hits: Vec<&str> = mcp_res["result"]["structuredContent"]["hits"]
        .as_array()
        .ok_or("mcp hits")?
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(mcp_hits, vec!["cyc", "unit"]);
    Ok(())
}

#[test]
fn cli_mcp_and_http_rpc_parity_for_graph_queries_and_topology_lint() -> TestResult {
    let tmp = setup_surfaces_graph_kb()?;
    let kb_dir = tmp.path().join("gkb");

    // 1. CLI query & lint
    let (code, q_cli) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "graph.descendants_of(parent_org)=gkb:hq",
            "--sort",
            "id:asc",
        ],
    )?;
    assert_eq!(code, 0);
    let hits: Vec<&str> = q_cli["hits"]
        .as_array()
        .ok_or("hits array")?
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(hits, vec!["div", "unit"]);

    let (lcode, lint_cli) = run_fes(&kb_dir, &["lint", "--rule", "relation_topology"])?;
    assert_eq!(lcode, 5);
    assert_eq!(lint_cli["error_count"].as_u64(), Some(2));

    // 2. MCP stdio kb_query
    verify_mcp_cycles(&kb_dir)?;

    // 3. HTTP /api/v2/rpc parity
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })?;
    let (st, rpc_res) = http_rpc(
        &daemon,
        &json!({
            "op": "query",
            "params": {
                "where": [{"target": "graph.ancestors_of(parent_org)", "op": "eq", "value": "gkb:unit"}],
                "sort": "id:asc"
            }
        }),
    )?;
    assert_eq!(st, 200);
    let rpc_hits: Vec<&str> = rpc_res["result"]["hits"]
        .as_array()
        .ok_or("rpc hits")?
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(rpc_hits, vec!["div", "hq"]);

    // 4. Negation & upstream_of parity + InvalidArgument exit code 2 on malformed graph.* query
    let (neg_code, neg_cli) = run_fes(
        &kb_dir,
        &[
            "query",
            "--where",
            "graph.descendants_of(parent_org)!=gkb:hq",
            "--sort",
            "id:asc",
        ],
    )?;
    assert_eq!(neg_code, 0);
    let neg_hits: Vec<&str> = neg_cli["hits"]
        .as_array()
        .ok_or("neg hits")?
        .iter()
        .filter_map(|h| h["id"].as_str())
        .collect();
    assert_eq!(neg_hits, vec!["cyc", "hq"]);

    let (bad_code, bad_cli) = run_fes(&kb_dir, &["query", "--where", "graph.max_depth=0"])?;
    assert_eq!(bad_code, 2);
    assert_eq!(bad_cli["error"]["code"].as_str(), Some("INVALID_ARGUMENT"));
    Ok(())
}
