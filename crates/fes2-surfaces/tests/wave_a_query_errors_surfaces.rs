#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

const LIB_TOML: &str = r#"library = "wave-a-lib"
[kbs]
pt = { path = "pt" }
geo = { path = "geo" }
"#;

const PT_KB_YAML: &str = r#"version: 2
name: pt
relations:
  related_events: { inverse: related_events }
types:
  event:
    fields:
      date: { type: date }
      importance: { type: number }
      related_events: { type: ref_list, target_types: [event], inverse: related_events }
"#;

const GEO_KB_YAML: &str = r#"version: 2
name: geo
types:
  place:
    protocols:
      temporal: { point: date }
      locatable: { address: address, country: country }
    fields:
      date: { type: date }
      address: { type: text }
      country: { type: text }
      region_code: { type: text }
"#;

struct SurfaceFixture {
    _tmp: TempDir,
    root: PathBuf,
    cache_dir: PathBuf,
}

impl SurfaceFixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let root = tmp.path().to_path_buf();
        let cache_dir = root.join(".cache");
        std::fs::create_dir_all(root.join("pt"))?;
        std::fs::create_dir_all(root.join("geo"))?;
        std::fs::write(root.join(".fes2-library.toml"), LIB_TOML)?;
        std::fs::write(root.join("pt/kb.yaml"), PT_KB_YAML)?;
        std::fs::write(root.join("geo/kb.yaml"), GEO_KB_YAML)?;
        std::fs::write(
            root.join("pt/evt-1.md"),
            "---\nid: evt-1\ntitle: Event One\ntype: event\ndate: 2025-03-10\nimportance: 9\nrelated_events: [evt-2]\n---\n\nEvent 1.\n",
        )?;
        std::fs::write(
            root.join("pt/evt-2.md"),
            "---\nid: evt-2\ntitle: Event Two\ntype: event\ndate: 2025-04-01\nimportance: 4\n---\n\nEvent 2.\n",
        )?;
        std::fs::write(
            root.join("geo/dc1.md"),
            "---\nid: dc1\ntitle: DC One\ntype: place\ndate: 2025-03-15\naddress: \"Washington, DC\"\ncountry: US\nregion_code: DC\n---\n\nDC 1.\n",
        )?;
        std::fs::write(
            root.join("geo/dc2.md"),
            "---\nid: dc2\ntitle: DC Two\ntype: place\ndate: 2025-03-20\naddress: \"Washington D.C.\"\ncountry: US\nregion_code: DC\n---\n\nDC 2.\n",
        )?;
        Ok(Self {
            _tmp: tmp,
            root,
            cache_dir,
        })
    }

    fn run_cli_json(&self, args: &[&str]) -> TestResult<(i32, Value)> {
        let out = Command::new(env!("CARGO_BIN_EXE_fes"))
            .env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .arg("-C")
            .arg(&self.root)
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

    #[cfg(unix)]
    fn http_rpc(&self, daemon: &DaemonHandle, body_json: &Value) -> TestResult<(u16, Value)> {
        let token = daemon.token();
        let addr = daemon.http_addr();
        let body = serde_json::to_string(body_json)?;
        let req = format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let mut stream = daemon.open_http_pair_stream()?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.write_all(req.as_bytes())?;
        stream.flush()?;
        let mut resp = String::new();
        stream.read_to_string(&mut resp)?;
        let (hdrs, body_str) = resp.split_once("\r\n\r\n").unwrap_or((&resp, ""));
        let status = hdrs
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or("bad HTTP status")?;
        Ok((status, serde_json::from_str(body_str)?))
    }

    fn run_mcp_query(&self, args_json: Value) -> TestResult<Value> {
        let mut mcp = Command::new(env!("CARGO_BIN_EXE_fes"))
            .env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .arg("-C")
            .arg(&self.root)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        {
            let mut sin = mcp.stdin.take().ok_or("missing mcp stdin")?;
            let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
            let call = json!({
                "jsonrpc":"2.0",
                "id":2,
                "method":"tools/call",
                "params":{"name":"kb_query","arguments": args_json}
            });
            writeln!(sin, "{init}\n{call}")?;
        }
        let out = mcp.wait_with_output()?;
        let mut lines = BufReader::new(out.stdout.as_slice()).lines();
        let _init_resp = lines.next();
        let line = lines.next().transpose()?.ok_or("missing mcp response")?;
        Ok(serde_json::from_str(&line)?)
    }
}

#[cfg(unix)]
#[test]
fn cli_http_and_mcp_return_consistent_invalid_argument_and_did_you_mean() -> TestResult {
    let fx = SurfaceFixture::new()?;
    let daemon = start_daemon(DaemonConfig {
        cwd: fx.root.clone(),
        cache_dir: Some(fx.cache_dir.clone()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(fx.root.join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })?;

    let cases: &[(&str, Option<&str>)] = &[
        ("importnce>=9", Some("importance")),
        ("importance>=nine", None),
        ("temporal.overlaps=2025-03", None),
        (
            "graph.reachable(relatd_events)=pt:evt-1",
            Some("related_events"),
        ),
        ("graph.reachable(related_events)=pt:no-such-entry", None),
    ];

    for &(expr, expected_dym) in cases {
        // 1. CLI (exit 2 + INVALID_ARGUMENT)
        let (code, cli_val) = fx.run_cli_json(&["query", "-k", "pt", "--where", expr])?;
        assert_eq!(code, 2, "CLI exit code for '{expr}': {cli_val}");
        assert_eq!(cli_val["error"]["code"], "INVALID_ARGUMENT", "CLI {expr}");
        if let Some(dym) = expected_dym {
            assert_eq!(cli_val["error"]["did_you_mean"][0], dym, "CLI {expr}");
        }

        // 2. HTTP RPC
        let (st, http_val) = fx.http_rpc(
            &daemon,
            &json!({
                "op": "query",
                "params": { "kbs": ["pt"], "where": [expr] }
            }),
        )?;
        assert_eq!(st, 200, "HTTP {expr}");
        assert_eq!(http_val["ok"], false, "HTTP {expr}");
        assert_eq!(http_val["error"]["code"], "INVALID_ARGUMENT", "HTTP {expr}");
        if let Some(dym) = expected_dym {
            assert_eq!(http_val["error"]["did_you_mean"][0], dym, "HTTP {expr}");
        }

        // 3. MCP
        let mcp_val = fx.run_mcp_query(json!({ "kbs": ["pt"], "where": [expr] }))?;
        assert_eq!(mcp_val["result"]["isError"], true, "MCP {expr}");
        let err_text = mcp_val["result"]["content"][0]["text"]
            .as_str()
            .ok_or("mcp text")?;
        let mcp_err: Value = serde_json::from_str(err_text)?;
        assert_eq!(mcp_err["code"], "INVALID_ARGUMENT", "MCP {expr}");
        if let Some(dym) = expected_dym {
            assert_eq!(mcp_err["did_you_mean"][0], dym, "MCP {expr}");
        }
    }

    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test]
fn quoted_in_values_unbalanced_quotes_and_partial_scope_work_across_surfaces() -> TestResult {
    let fx = SurfaceFixture::new()?;
    let daemon = start_daemon(DaemonConfig {
        cwd: fx.root.clone(),
        cache_dir: Some(fx.cache_dir.clone()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(fx.root.join("serve-in.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })?;

    // Quoted IN with commas works identically across CLI, HTTP, and MCP
    let quoted_expr = r#"locatable.address IN "washington, dc","washington d.c""#;
    let (q_code, q_cli) = fx.run_cli_json(&["query", "-k", "geo", "--where", quoted_expr])?;
    assert_eq!(q_code, 0, "CLI quoted IN failed: {q_cli}");
    assert_eq!(q_cli["total"], 2);

    let (q_st, q_http) = fx.http_rpc(
        &daemon,
        &json!({
            "op": "query",
            "params": { "kbs": ["geo"], "where": [quoted_expr] }
        }),
    )?;
    assert_eq!(q_st, 200);
    assert_eq!(q_http["result"]["total"], 2);

    let q_mcp = fx.run_mcp_query(json!({ "kbs": ["geo"], "where": [quoted_expr] }))?;
    assert_eq!(q_mcp["result"]["isError"], false);
    assert_eq!(q_mcp["result"]["structuredContent"]["total"], 2);

    // Unbalanced quote in IN fails with exit 2 / INVALID_ARGUMENT
    let (u_code, u_cli) = fx.run_cli_json(&[
        "query",
        "-k",
        "geo",
        "--where",
        r#"locatable.address IN "washington, dc"#,
    ])?;
    assert_eq!(u_code, 2, "unbalanced quote: {u_cli}");
    assert_eq!(u_cli["error"]["code"], "INVALID_ARGUMENT");

    // Multi-KB partial scope (region_code only in geo) succeeds & reports filters_dropped
    let (p_code, p_cli) = fx.run_cli_json(&["query", "--where", "region_code=DC"])?;
    assert_eq!(p_code, 0, "partial field failed: {p_cli}");
    assert_eq!(p_cli["total"], 2);
    assert!(
        p_cli["filters_dropped"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v
                .as_str()
                .is_some_and(|s| s.contains("region_code") && s.contains("pt")))),
        "expected partial field note in filters_dropped: {p_cli}"
    );

    daemon.shutdown();
    Ok(())
}

#[test]
fn cli_help_query_syntax_documents_quoted_in_values() -> TestResult {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .args(["help", "query-syntax"])
        .output()?;
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("washington, dc") || stdout.contains("quote"),
        "expected IN quoting guidance in `fes help query-syntax`, got:\n{stdout}"
    );
    Ok(())
}
