#![allow(clippy::unwrap_used)]
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    cache_dir: PathBuf,
}

impl Fixture {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let root = tmp.path().to_path_buf();
        let cache_dir = root.join(".test-cache");
        std::fs::create_dir_all(root.join("alpha"))?;
        std::fs::write(
            root.join(".fes2-library.toml"),
            "library = \"no-fields-lib\"\n[kbs]\nalpha = { path = \"alpha\" }\n",
        )?;
        std::fs::write(
            root.join("alpha/kb.yaml"),
            concat!(
                "schema_version: 2\n",
                "kb: alpha\n",
                "types:\n",
                "  claim:\n",
                "    fields:\n",
                "      tags: { type: list }\n",
                "      priority: { type: integer }\n",
                "      source_note: { type: text }\n",
                "    meta_fields: defaults\n",
            ),
        )?;
        std::fs::write(
            root.join("alpha/c-1.md"),
            concat!(
                "---\n",
                "id: c-1\n",
                "title: First Claim\n",
                "type: claim\n",
                "tags: [core, evidence]\n",
                "priority: 7\n",
                "source_note: Primary ledger note\n",
                "---\n",
                "# Heading One\n\n",
                "First body paragraph.\n",
            ),
        )?;
        std::fs::write(
            root.join("alpha/c-2.md"),
            concat!(
                "---\n",
                "id: c-2\n",
                "title: Second Claim\n",
                "type: claim\n",
                "tags: [secondary]\n",
                "priority: 3\n",
                "source_note: Secondary ledger note\n",
                "---\n",
                "# Heading Two\n\n",
                "Second body paragraph.\n",
            ),
        )?;
        let fx = Self {
            _tmp: tmp,
            root,
            cache_dir,
        };
        let (code, _, err) = fx.run_cli(
            &[
                "meta",
                "verify",
                "alpha:c-1",
                "--target",
                "entry",
                "--source",
                "https://example.org/doc",
                "--source-tier",
                "1A",
                "--note",
                "verified check",
            ],
            None,
        )?;
        assert_eq!(code, 0, "seed meta verify failed: {err}");
        let (sc, _, serr) = fx.run_cli(&["sync"], None)?;
        assert_eq!(sc, 0, "seed sync failed: {serr}");
        Ok(fx)
    }

    fn run_cli(
        &self,
        args: &[&str],
        stdin_data: Option<&str>,
    ) -> TestResult<(i32, String, String)> {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
        cmd.env("FES2_CACHE_DIR", &self.cache_dir)
            .env("FES2_DENY_DEFAULT_CACHE", "1")
            .args(["-C", self.root.to_str().unwrap()])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd.stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut child = cmd.spawn()?;
        if let Some(input) = stdin_data {
            child
                .stdin
                .as_mut()
                .ok_or("missing stdin")?
                .write_all(input.as_bytes())?;
        }
        let out = child.wait_with_output()?;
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
            .args(["-C", self.root.to_str().unwrap(), "mcp"])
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
        assert_eq!(out.status.code(), Some(0));
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).unwrap())
            .collect())
    }

    #[cfg(unix)]
    fn daemon_with_socket(&self, socket: Option<PathBuf>) -> TestResult<DaemonHandle> {
        Ok(start_daemon(DaemonConfig {
            cwd: self.root.clone(),
            cache_dir: Some(self.cache_dir.clone()),
            bind: "127.0.0.1:0".into(),
            socket,
            token_file: Some(self.root.join("serve.token")),
            sync_interval_ms: 60_000,
            authorizer: None,
        })?)
    }

    #[cfg(unix)]
    fn daemon(&self) -> TestResult<DaemonHandle> {
        self.daemon_with_socket(None)
    }
}

#[cfg(unix)]
fn post_rpc_path(daemon: &DaemonHandle, path: &str, req: &Value) -> TestResult<(u16, Value)> {
    let mut stream = daemon.open_http_pair_stream()?;
    let host = daemon.http_addr();
    let payload = req.to_string();
    let raw = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        daemon.token(),
        payload.len()
    );
    stream.write_all(raw.as_bytes())?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (head, body) = resp
        .split_once("\r\n\r\n")
        .ok_or("malformed HTTP response")?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or("missing status")?;
    Ok((status, serde_json::from_str(body)?))
}

fn assert_no_fields(val: &Value, ctx: &str) {
    assert!(
        val.as_object().and_then(|o| o.get("fields")).is_none(),
        "expected 'fields' omitted ({ctx}): {val}"
    );
}

#[test]
fn get_no_fields_omits_fields_for_single_entry_formats() -> TestResult {
    let fx = Fixture::new()?;

    // Default `get` keeps `fields` intact
    let (dc, dout, derr) = fx.run_cli(&["--format", "json", "get", "alpha:c-1"], None)?;
    assert_eq!(dc, 0, "default get failed: {derr}");
    let dval: Value = serde_json::from_str(&dout)?;
    assert_eq!(dval["fields"]["priority"], 7);
    assert_eq!(dval["fields"]["source_note"], "Primary ledger note");

    // Single `get --no-fields` across live and `--from-index`
    for extra in [&[][..], &["--from-index"][..]] {
        let mut json_args = vec!["--format", "json", "get", "alpha:c-1", "--no-fields"];
        json_args.extend_from_slice(extra);
        let (jc, jout, jerr) = fx.run_cli(&json_args, None)?;
        assert_eq!(jc, 0, "json failed: {jerr}");
        let jval: Value = serde_json::from_str(&jout)?;
        assert_no_fields(&jval, "json");
        assert!(jval["body"]
            .as_str()
            .unwrap()
            .contains("First body paragraph."));
    }

    let (mfc, mfout, mferr) = fx.run_cli(
        &[
            "--format",
            "json",
            "get",
            "alpha:c-1",
            "--no-fields",
            "--with-meta-fields",
        ],
        None,
    )?;
    assert_eq!(mfc, 0, "with-meta-fields failed: {mferr}");
    let mfval: Value = serde_json::from_str(&mfout)?;
    assert_no_fields(&mfval, "with-meta-fields");
    assert!(mfval.get("meta_fields").is_some(), "{mfval}");

    let (oc, oout, oerr) = fx.run_cli(
        &[
            "--format",
            "json",
            "get",
            "alpha:c-1",
            "--no-fields",
            "--outline",
        ],
        None,
    )?;
    assert_eq!(oc, 0, "outline failed: {oerr}");
    let oval: Value = serde_json::from_str(&oout)?;
    assert_no_fields(&oval, "outline");
    assert_eq!(oval["outline"]["headings"][0]["text"], "Heading One");

    let (jlc, jlout, jlerr) = fx.run_cli(
        &["--format", "jsonl", "get", "alpha:c-1", "--no-fields"],
        None,
    )?;
    assert_eq!(jlc, 0, "jsonl failed: {jlerr}");
    assert_no_fields(&serde_json::from_str(jlout.trim())?, "jsonl");

    let (yc, yout, yerr) = fx.run_cli(
        &["--format", "yaml", "get", "alpha:c-1", "--no-fields"],
        None,
    )?;
    assert_eq!(yc, 0, "yaml failed: {yerr}");
    let yval: Value = fes2_model::yaml::from_str(&yout)?;
    assert!(
        yval.as_object().unwrap().get("fields").is_none(),
        "expected 'fields' omitted in yaml:\n{yout}"
    );

    let (mc, mout, merr) = fx.run_cli(
        &["--format", "markdown", "get", "alpha:c-1", "--no-fields"],
        None,
    )?;
    assert_eq!(mc, 0, "markdown failed: {merr}");
    assert!(!mout.contains("- Fields:"), "{mout}");
    assert!(mout.contains("First body paragraph."), "{mout}");

    let (tc, tout, terr) = fx.run_cli(
        &["--format", "text", "get", "alpha:c-1", "--no-fields"],
        None,
    )?;
    assert_eq!(tc, 0, "text failed: {terr}");
    assert!(!tout.contains("\nfields:"), "{tout}");
    assert!(tout.contains("First body paragraph."), "{tout}");
    Ok(())
}

#[test]
fn get_no_fields_omits_fields_for_stdin_get_many_and_batch() -> TestResult {
    let fx = Fixture::new()?;
    let stdin_ids = "alpha:c-1\nalpha:c-2\n";

    let (bjc, bjout, bjerr) = fx.run_cli(
        &["--format", "json", "get", "-", "--no-fields"],
        Some(stdin_ids),
    )?;
    assert_eq!(bjc, 0, "get - json failed: {bjerr}");
    let bjarr: Value = serde_json::from_str(&bjout)?;
    let items = bjarr.as_array().unwrap();
    assert_eq!(items.len(), 2);
    for item in items {
        assert_no_fields(item, "get - json");
    }

    let (bjlc, bjlout, bjlerr) = fx.run_cli(
        &["--format", "jsonl", "get", "-", "--no-fields"],
        Some(stdin_ids),
    )?;
    assert_eq!(bjlc, 0, "get - jsonl failed: {bjlerr}");
    let jlines: Vec<Value> = bjlout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(jlines.len(), 2);
    for line in &jlines {
        assert_no_fields(line, "get - jsonl");
    }

    let (byc, byout, byerr) = fx.run_cli(
        &["--format", "yaml", "get", "-", "--no-fields"],
        Some(stdin_ids),
    )?;
    assert_eq!(byc, 0, "get - yaml failed: {byerr}");
    let byval: Value = fes2_model::yaml::from_str(&byout)?;
    let yseq = byval.as_array().unwrap();
    assert_eq!(yseq.len(), 2);
    for item in yseq {
        assert!(
            item.as_object().unwrap().get("fields").is_none(),
            "expected 'fields' omitted on get - yaml item:\n{byout}"
        );
    }

    let (bmc, bmout, bmerr) = fx.run_cli(
        &["--format", "markdown", "get", "-", "--no-fields"],
        Some(stdin_ids),
    )?;
    assert_eq!(bmc, 0, "get - markdown failed: {bmerr}");
    assert!(!bmout.contains("- Fields:"), "{bmout}");

    let (btc, btout, bterr) = fx.run_cli(
        &["--format", "text", "get", "-", "--no-fields"],
        Some(stdin_ids),
    )?;
    assert_eq!(btc, 0, "get - text failed: {bterr}");
    assert!(!btout.contains("\nfields:"), "{btout}");

    let batch_in = concat!(
        "[\"get\", \"alpha:c-1\", \"--no-fields\"]\n",
        "[\"get\", \"alpha:c-1\", \"alpha:c-2\", \"--no-fields\"]\n",
    );
    let (bc, bout, berr) = fx.run_cli(&["batch"], Some(batch_in))?;
    assert_eq!(bc, 0, "batch failed: {berr}");
    let b_lines: Vec<Value> = bout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(b_lines.len(), 2);
    assert_no_fields(&b_lines[0]["result"], "batch[0]");
    for entry in b_lines[1]["result"].as_array().unwrap() {
        assert_no_fields(entry, "batch[1]");
    }

    Ok(())
}

#[cfg(unix)]
#[test]
fn get_no_fields_omits_fields_across_mcp_and_http_rpc() -> TestResult {
    let fx = Fixture::new()?;

    // 1. MCP `kb_get` schema & calls (single, batch `ids`, default vs `include_fields: false`)
    let resps = fx.run_mcp_batch(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "kb_get", "arguments": {"kb": "alpha", "id": "c-1"}}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "kb_get", "arguments": {"kb": "alpha", "id": "c-1", "include_fields": false}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "kb_get", "arguments": {"kb": "alpha", "ids": ["c-1", "c-2"], "include_fields": false}}}),
    ])?;

    let tools = resps[0]["result"]["tools"].as_array().unwrap();
    let kb_get = tools.iter().find(|t| t["name"] == "kb_get").unwrap();
    assert_eq!(
        kb_get["inputSchema"]["properties"]["include_fields"]["type"],
        "boolean"
    );

    assert_eq!(resps[1]["result"]["isError"], false);
    assert_eq!(
        resps[1]["result"]["structuredContent"]["fields"]["priority"],
        7
    );

    assert_eq!(resps[2]["result"]["isError"], false);
    assert_no_fields(&resps[2]["result"]["structuredContent"], "MCP single");

    assert_eq!(resps[3]["result"]["isError"], false);
    let batch_sc = resps[3]["result"]["structuredContent"]["entries"]
        .as_array()
        .unwrap();
    assert_eq!(batch_sc.len(), 2);
    for item in batch_sc {
        assert_no_fields(item, "MCP batch");
    }

    // 2. HTTP RPC `/api/v2/rpc` (`get` + `get_many`, including mixed `include_fields`)
    let daemon = fx.daemon()?;
    let (s_def, r_def) = post_rpc_path(
        &daemon,
        "/api/v2/rpc",
        &json!({"op": "get", "params": {"kb": "alpha", "id": "c-1"}}),
    )?;
    assert_eq!(s_def, 200);
    assert_eq!(r_def["result"]["fields"]["priority"], 7);

    let (s_no, r_no) = post_rpc_path(
        &daemon,
        "/api/v2/rpc",
        &json!({"op": "get", "params": {"kb": "alpha", "id": "c-1", "include_fields": false}}),
    )?;
    assert_eq!(s_no, 200);
    assert_no_fields(&r_no["result"], "HTTP RPC get");

    let (s_many, r_many) = post_rpc_path(
        &daemon,
        "/api/v2/rpc",
        &json!({
            "op": "get_many",
            "params": [
                {"kb": "alpha", "id": "c-1", "include_fields": false},
                {"kb": "alpha", "id": "c-2", "include_fields": true}
            ]
        }),
    )?;
    assert_eq!(s_many, 200);
    let many_arr = r_many["result"].as_array().unwrap();
    assert_eq!(many_arr.len(), 2);
    assert_no_fields(&many_arr[0], "HTTP RPC get_many[0]");
    assert_eq!(many_arr[1]["fields"]["priority"], 3);

    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test]
fn get_no_fields_omits_fields_in_http_rpc_batch_and_reversed_mixed_get_many() -> TestResult {
    let fx = Fixture::new()?;
    let daemon = fx.daemon()?;

    let (status, batch_val) = post_rpc_path(
        &daemon,
        "/api/v2/rpc/batch",
        &json!([
            {"op": "get", "params": {"kb": "alpha", "id": "c-1", "include_fields": false}},
            {"op": "get", "params": {"kb": "alpha", "id": "c-1", "include_fields": true}},
            {
                "op": "get_many",
                "params": [
                    {"kb": "alpha", "id": "c-1", "include_fields": true},
                    {"kb": "alpha", "id": "c-2", "include_fields": false}
                ]
            }
        ]),
    )?;
    assert_eq!(status, 200);
    let items = batch_val.as_array().unwrap();
    assert_eq!(items.len(), 3);
    assert!(
        items[0]["result"]
            .as_object()
            .unwrap()
            .get("fields")
            .is_none(),
        "batch[0] must omit fields: {}",
        items[0]
    );
    assert_eq!(items[1]["result"]["fields"]["priority"], 7);

    let mixed = items[2]["result"].as_array().unwrap();
    assert_eq!(mixed.len(), 2);
    assert_eq!(mixed[0]["fields"]["priority"], 7);
    assert!(
        mixed[1].as_object().unwrap().get("fields").is_none(),
        "batch[2][1] reversed mixed get_many must omit fields: {}",
        mixed[1]
    );

    daemon.shutdown();
    Ok(())
}

#[cfg(unix)]
#[test]
fn get_no_fields_unix_socket_and_rpc_envelope_roundtrip_without_fields() -> TestResult {
    use fes2_model::{Outcome, RpcEnvelope};
    use std::io::{BufRead, BufReader};

    let fx = Fixture::new()?;
    let daemon = fx.daemon()?;

    // 1. Unix RPC wire request with `include_fields: false` omits `"fields"` and round-trips via `RpcEnvelope::from_json_str`
    let wire_req = json!({
        "cwd": fx.root,
        "request": {
            "op": "get",
            "params": { "kb": "alpha", "id": "c-1", "include_fields": false }
        }
    });
    let mut sock = daemon.open_unix_pair_stream()?;
    writeln!(sock, "{wire_req}")?;
    sock.flush()?;
    let mut raw_line = String::new();
    BufReader::new(sock).read_line(&mut raw_line)?;
    let raw_val: Value = serde_json::from_str(&raw_line)?;
    assert_eq!(raw_val["ok"], true);
    assert_no_fields(&raw_val["result"], "Unix socket get");

    let parsed_env = RpcEnvelope::from_json_str(&raw_line)?;
    assert!(parsed_env.ok);
    let Some(Outcome::Entry(entry)) = parsed_env.result else {
        panic!("expected Outcome::Entry");
    };
    assert!(entry.fields.is_empty());

    // 2. Unmasked Unix RPC (`include_fields: true`) preserves `"fields"`
    let wire_default = json!({
        "cwd": fx.root,
        "request": {
            "op": "get",
            "params": { "kb": "alpha", "id": "c-1", "include_fields": true }
        }
    });
    let mut sock_def = daemon.open_unix_pair_stream()?;
    writeln!(sock_def, "{wire_default}")?;
    sock_def.flush()?;
    let mut def_line = String::new();
    BufReader::new(sock_def).read_line(&mut def_line)?;
    let def_val: Value = serde_json::from_str(&def_line)?;
    assert_eq!(def_val["result"]["fields"]["priority"], 7);

    daemon.shutdown();
    Ok(())
}
