// The harness drives the daemon over `DaemonHandle::open_http_pair_stream`,
// which is Unix-only.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]
use fes2_model::param_bounds::{
    MAX_BUDGET_WORDS, MAX_LEASE_TTL_SECS, MAX_NEIGHBOR_DEPTH, MAX_QUERY_LIMIT, MAX_QUERY_OFFSET,
};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

struct Harness {
    _tmp: TempDir,
    kb_dir: PathBuf,
    cache_dir: PathBuf,
    daemon: DaemonHandle,
    token: String,
}

impl Harness {
    fn new() -> TestResult<Self> {
        let tmp = TempDir::new()?;
        let kb_dir = tmp.path().join("proj");
        let cache_dir = tmp.path().join("cache");
        let token_file = tmp.path().join("daemon.token");
        let (c1, _, e1) = run_fes_raw(
            tmp.path(),
            &cache_dir,
            &[
                "init",
                kb_dir.to_str().unwrap(),
                "--name",
                "proj",
                "--template",
                "software",
            ],
        )?;
        assert_eq!(c1, 0, "init failed: {e1}");
        let (c2, _, e2) = run_fes_raw(
            &kb_dir,
            &cache_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                "task-1",
                "--title",
                "Initial Task",
                "-f",
                "kind=feature",
                "-f",
                "status=accepted",
                "--body",
                "Body text.",
            ],
        )?;
        assert_eq!(c2, 0, "create failed: {e2}");
        let daemon = start_daemon(DaemonConfig {
            cwd: kb_dir.clone(),
            cache_dir: Some(cache_dir.clone()),
            bind: "127.0.0.1:0".into(),
            socket: None,
            token_file: Some(token_file),
            sync_interval_ms: 200,
            authorizer: None,
        })?;
        let token = daemon.token().to_owned();
        Ok(Self {
            _tmp: tmp,
            kb_dir,
            cache_dir,
            daemon,
            token,
        })
    }

    fn cli(&self, args: &[&str]) -> TestResult<(i32, Value, String)> {
        let (code, stdout, stderr) = run_fes_raw(&self.kb_dir, &self.cache_dir, args)?;
        let val = serde_json::from_str::<Value>(&stdout)
            .or_else(|_| serde_json::from_str::<Value>(&stderr))
            .unwrap_or(Value::Null);
        Ok((code, val, stderr))
    }

    fn rpc(&self, req: &Value) -> TestResult<(u16, Value)> {
        let mut stream = self.daemon.open_http_pair_stream()?;
        let host = self.daemon.http_addr();
        let payload = req.to_string();
        let raw = format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            self.token,
            payload.len()
        );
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

    fn mcp_stdio_batch(&self, requests: &[Value]) -> TestResult<Vec<Value>> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
            .env("FES2_CACHE_DIR", &self.cache_dir)
            .args(["-C", self.kb_dir.to_str().unwrap(), "mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        {
            let stdin = child.stdin.as_mut().ok_or("missing stdin")?;
            for req in requests {
                writeln!(stdin, "{req}")?;
            }
        }
        let out = child.wait_with_output()?;
        assert_eq!(
            out.status.code(),
            Some(0),
            "mcp stdio exited non-zero: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut parsed = Vec::new();
        for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
            parsed.push(serde_json::from_str(line)?);
        }
        Ok(parsed)
    }
}

fn run_fes_raw(cwd: &Path, cache_dir: &Path, args: &[&str]) -> TestResult<(i32, String, String)> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .args(["-C", cwd.to_str().unwrap(), "--format", "json"])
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

fn mcp_call(id: usize, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments }
    })
}

fn extract_mcp_error(resp: &Value) -> Value {
    assert_eq!(resp["result"]["isError"], true, "expected isError: {resp}");
    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    serde_json::from_str(text).unwrap()
}

struct ParityCase<'a> {
    label: &'a str,
    expected_code: &'a str,
    expected_cli_exit: i32,
    cli_args: Vec<&'a str>,
    rpc_req: Value,
    mcp_tool: &'a str,
    mcp_args: Value,
}

fn assert_parity_cases(h: &Harness, cases: &[ParityCase<'_>]) -> TestResult {
    let mcp_reqs: Vec<Value> = cases
        .iter()
        .enumerate()
        .map(|(idx, c)| mcp_call(idx + 1, c.mcp_tool, c.mcp_args.clone()))
        .collect();
    let mcp_resps = h.mcp_stdio_batch(&mcp_reqs)?;
    assert_eq!(mcp_resps.len(), cases.len());

    for (case, mcp_resp) in cases.iter().zip(&mcp_resps) {
        let (cli_code, cli_val, cli_stderr) = h.cli(&case.cli_args)?;
        assert_eq!(
            cli_code, case.expected_cli_exit,
            "[{}] CLI exit mismatch; stderr={cli_stderr}",
            case.label
        );
        if cli_val != Value::Null {
            assert_eq!(
                cli_val["error"]["code"], case.expected_code,
                "[{}] CLI error code mismatch: {cli_val}",
                case.label
            );
        }

        let (_status, rpc_val) = h.rpc(&case.rpc_req)?;
        assert_eq!(
            rpc_val["ok"], false,
            "[{}] RPC ok=false: {rpc_val}",
            case.label
        );
        assert_eq!(
            rpc_val["error"]["code"], case.expected_code,
            "[{}] RPC error code mismatch: {rpc_val}",
            case.label
        );

        let mcp_err = extract_mcp_error(mcp_resp);
        assert_eq!(
            mcp_err["code"], case.expected_code,
            "[{}] MCP error code mismatch: {mcp_err}",
            case.label
        );
    }
    Ok(())
}

#[test]
fn parity_matrix_numeric_bounds_and_enums() -> TestResult {
    let h = Harness::new()?;
    let too_deep = (MAX_NEIGHBOR_DEPTH + 1).to_string();
    let too_long_ttl = (MAX_LEASE_TTL_SECS + 1).to_string();
    let too_many_words = (MAX_BUDGET_WORDS + 1).to_string();
    let too_many_hits = (MAX_QUERY_LIMIT + 1).to_string();
    let too_far_offset = (MAX_QUERY_OFFSET + 1).to_string();

    let numeric_cases = vec![
        ParityCase {
            label: "neighbors depth=0",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["neighbors", "task-1", "--depth", "0"],
            rpc_req: json!({"op": "neighbors", "params": {"id": "task-1", "depth": 0}}),
            mcp_tool: "kb_neighbors",
            mcp_args: json!({"id": "task-1", "depth": 0}),
        },
        ParityCase {
            label: "neighbors depth>max",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["neighbors", "task-1", "--depth", &too_deep],
            rpc_req: json!({"op": "neighbors", "params": {"id": "task-1", "depth": MAX_NEIGHBOR_DEPTH + 1}}),
            mcp_tool: "kb_neighbors",
            mcp_args: json!({"id": "task-1", "depth": MAX_NEIGHBOR_DEPTH + 1}),
        },
        ParityCase {
            label: "queue claim ttl_secs=0",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["queue", "claim", "task-1", "--worker", "w1", "--ttl", "0"],
            rpc_req: json!({"op": "queue_claim", "params": {"id": "task-1", "worker_id": "w1", "ttl_secs": 0}}),
            mcp_tool: "queue_act",
            mcp_args: json!({"action": "claim", "id": "task-1", "worker_id": "w1", "ttl_secs": 0}),
        },
        ParityCase {
            label: "queue claim ttl_secs>max",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec![
                "queue",
                "claim",
                "task-1",
                "--worker",
                "w1",
                "--ttl",
                &too_long_ttl,
            ],
            rpc_req: json!({"op": "queue_claim", "params": {"id": "task-1", "worker_id": "w1", "ttl_secs": MAX_LEASE_TTL_SECS + 1}}),
            mcp_tool: "queue_act",
            mcp_args: json!({"action": "claim", "id": "task-1", "worker_id": "w1", "ttl_secs": MAX_LEASE_TTL_SECS + 1}),
        },
        ParityCase {
            label: "orient budget_words=0",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["orient", "task-1", "--budget", "0"],
            rpc_req: json!({"op": "orient", "params": {"id": "task-1", "budget_words": 0}}),
            mcp_tool: "kb_orient",
            mcp_args: json!({"id": "task-1", "budget_words": 0}),
        },
        ParityCase {
            label: "orient budget_words>max",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["orient", "task-1", "--budget", &too_many_words],
            rpc_req: json!({"op": "orient", "params": {"id": "task-1", "budget_words": MAX_BUDGET_WORDS + 1}}),
            mcp_tool: "kb_orient",
            mcp_args: json!({"id": "task-1", "budget_words": MAX_BUDGET_WORDS + 1}),
        },
        ParityCase {
            label: "query limit>max",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--limit", &too_many_hits],
            rpc_req: json!({"op": "query", "params": {"limit": MAX_QUERY_LIMIT + 1}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"limit": MAX_QUERY_LIMIT + 1}),
        },
        ParityCase {
            label: "query offset>max",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--offset", &too_far_offset],
            rpc_req: json!({"op": "query", "params": {"offset": MAX_QUERY_OFFSET + 1}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"offset": MAX_QUERY_OFFSET + 1}),
        },
    ];
    assert_parity_cases(&h, &numeric_cases)
}

#[test]
fn parity_matrix_unknown_enums() -> TestResult {
    let h = Harness::new()?;
    let enum_cases = vec![
        ParityCase {
            label: "query unknown mode",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--mode", "quantum"],
            rpc_req: json!({"op": "query", "params": {"mode": "quantum"}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"mode": "quantum"}),
        },
        ParityCase {
            label: "query unknown epistemic",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--epistemic", "mythical"],
            rpc_req: json!({"op": "query", "params": {"epistemic_filter": "mythical"}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"epistemic": "mythical"}),
        },
        ParityCase {
            label: "meta list unknown kind",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["meta", "list", "task-1", "--kind", "bogus_kind"],
            rpc_req: json!({"op": "meta_list", "params": {"id": "task-1", "kind": "bogus_kind"}}),
            mcp_tool: "kb_meta_list",
            mcp_args: json!({"id": "task-1", "kind": "bogus_kind"}),
        },
        ParityCase {
            label: "meta verify unknown verdict",
            expected_code: "VALIDATION_FAILED",
            expected_cli_exit: 1,
            cli_args: vec![
                "meta",
                "verify",
                "task-1",
                "--source",
                "ext-1",
                "--verdict",
                "bogus",
                "--note",
                "n",
            ],
            rpc_req: json!({"op": "meta_append", "params": {"id": "task-1", "kind": "verification", "source_ref": "ext-1", "verdict": "bogus", "note": "n"}}),
            mcp_tool: "kb_meta_append",
            mcp_args: json!({"id": "task-1", "kind": "verification", "source_ref": "ext-1", "verdict": "bogus", "note": "n"}),
        },
    ];
    assert_parity_cases(&h, &enum_cases)
}

#[test]
fn parity_matrix_malformed_dates_and_whitespace_titles() -> TestResult {
    let h = Harness::new()?;
    let cases = vec![
        ParityCase {
            label: "query since=2026-99-99",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--since", "2026-99-99"],
            rpc_req: json!({"op": "query", "params": {"since": "2026-99-99"}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"since": "2026-99-99"}),
        },
        ParityCase {
            label: "query since=yesterday",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["query", "--since", "yesterday"],
            rpc_req: json!({"op": "query", "params": {"since": "yesterday"}}),
            mcp_tool: "kb_query",
            mcp_args: json!({"since": "yesterday"}),
        },
        ParityCase {
            label: "queue pulse since=2026-99-99",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec!["queue", "pulse", "--since", "2026-99-99"],
            rpc_req: json!({"op": "queue_pulse", "params": {"since": "2026-99-99"}}),
            mcp_tool: "queue_inspect",
            mcp_args: json!({"action": "pulse", "since": "2026-99-99"}),
        },
        ParityCase {
            label: "queue park retest_after=2026-13-45",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec![
                "queue",
                "park",
                "task-1",
                "--awaiting",
                "vendor",
                "--retest-after",
                "2026-13-45",
            ],
            rpc_req: json!({"op": "queue_park", "params": {"id": "task-1", "awaiting": "vendor", "retest_after": "2026-13-45"}}),
            mcp_tool: "queue_act",
            mcp_args: json!({"action": "park", "id": "task-1", "awaiting": "vendor", "retest_after": "2026-13-45"}),
        },
        ParityCase {
            label: "meta verify as_of=not-a-date",
            expected_code: "INVALID_ARGUMENT",
            expected_cli_exit: 2,
            cli_args: vec![
                "meta",
                "verify",
                "task-1",
                "--source",
                "ext-1",
                "--as-of",
                "not-a-date",
                "--note",
                "n",
            ],
            rpc_req: json!({"op": "meta_append", "params": {"id": "task-1", "kind": "verification", "source_ref": "ext-1", "data": {"as_of": "not-a-date"}, "note": "n"}}),
            mcp_tool: "kb_meta_append",
            mcp_args: json!({"id": "task-1", "kind": "verification", "source_ref": "ext-1", "data": {"as_of": "not-a-date"}, "note": "n"}),
        },
        ParityCase {
            label: "create whitespace title",
            expected_code: "VALIDATION_FAILED",
            expected_cli_exit: 1,
            cli_args: vec!["create", "-t", "note", "--id", "blank-1", "--title", "   "],
            rpc_req: json!({"op": "create", "params": {"entry_type": "note", "id": "blank-1", "title": "   "}}),
            mcp_tool: "kb_create",
            mcp_args: json!({"entry_type": "note", "id": "blank-1", "title": "   "}),
        },
        ParityCase {
            label: "patch whitespace title",
            expected_code: "VALIDATION_FAILED",
            expected_cli_exit: 1,
            cli_args: vec!["patch", "task-1", "--set", "title=   "],
            rpc_req: json!({"op": "patch", "params": {"id": "task-1", "ops": [{"Set": {"field": "title", "value": "   "}}]}}),
            mcp_tool: "kb_patch",
            mcp_args: json!({"id": "task-1", "ops": [{"op": "set", "field": "title", "value": "   "}]}),
        },
    ];
    assert_parity_cases(&h, &cases)
}

#[test]
fn cli_refuses_duplicate_fields_and_conflicting_body_inputs() -> TestResult {
    let h = Harness::new()?;
    let body_path = h._tmp.path().join("body.md");
    std::fs::write(&body_path, "File body.\n")?;

    let (dup_code, dup_val, dup_err) = h.cli(&[
        "create",
        "-t",
        "backlog_item",
        "--title",
        "Dup Fields",
        "-f",
        "kind=feature",
        "-f",
        "kind=bug",
    ])?;
    assert_eq!(dup_code, 2, "expected exit 2 on duplicate -f: {dup_err}");
    assert_eq!(dup_val["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        dup_val["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("duplicate"),
        "expected duplicate hint: {dup_val}"
    );

    for args in [
        vec![
            "create",
            "-t",
            "note",
            "--title",
            "Conflict Body",
            "--body",
            "Inline",
            "--body-file",
            body_path.to_str().unwrap(),
        ],
        vec![
            "create",
            "-t",
            "note",
            "--title",
            "Conflict Stdin",
            "--body-file",
            "-",
            "--body",
            "Inline",
        ],
    ] {
        let (code, _, stderr) = h.cli(&args)?;
        assert_eq!(
            code, 2,
            "expected exit 2 for conflicting body args {args:?}, stderr={stderr}"
        );
    }
    Ok(())
}

#[test]
fn mcp_enforces_schema_bounds_unknown_properties_and_strict_types() -> TestResult {
    let h = Harness::new()?;
    let resps = h.mcp_stdio_batch(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
        mcp_call(2, "kb_query", json!({"limt": 5})),
        mcp_call(
            3,
            "kb_create",
            json!({"title": "Str Bool False", "dry_run": "false"}),
        ),
        mcp_call(
            4,
            "kb_create",
            json!({"title": "Str Bool True", "dry_run": "true"}),
        ),
        mcp_call(5, "kb_query", json!({"rerank": 1})),
        mcp_call(6, "kb_query", json!({"limit": "10"})),
        mcp_call(7, "kb_neighbors", json!({"id": "task-1", "depth": 1.5})),
        mcp_call(
            8,
            "queue_act",
            json!({"action": "review", "id": "task-1", "verdict": "maybe"}),
        ),
    ])?;

    let tools = resps[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "must remain strictly 15 static MCP tools");
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(
            tool["inputSchema"]["additionalProperties"], false,
            "tool {name} must declare additionalProperties: false"
        );
    }
    let neighbors_schema = tools.iter().find(|t| t["name"] == "kb_neighbors").unwrap();
    assert_eq!(
        neighbors_schema["inputSchema"]["properties"]["depth"]["minimum"],
        1
    );
    assert_eq!(
        neighbors_schema["inputSchema"]["properties"]["depth"]["maximum"],
        MAX_NEIGHBOR_DEPTH
    );

    // Unknown property includes closest did_you_mean hint
    let err_typo = extract_mcp_error(&resps[1]);
    assert_eq!(err_typo["code"], "INVALID_ARGUMENT");
    assert!(
        err_typo["message"]
            .as_str()
            .unwrap_or("")
            .contains("did you mean 'limit'?"),
        "expected closest typo suggestion: {err_typo}"
    );
    assert_eq!(err_typo["did_you_mean"][0], "limit");

    // String/number booleans and string/float integers strictly rejected (never coerced)
    for (idx, label) in [
        (2, "dry_run=\"false\""),
        (3, "dry_run=\"true\""),
        (4, "rerank=1"),
        (5, "limit=\"10\""),
        (6, "depth=1.5"),
        (7, "review verdict=\"maybe\""),
    ] {
        let err = extract_mcp_error(&resps[idx]);
        assert_eq!(
            err["code"], "INVALID_ARGUMENT",
            "expected INVALID_ARGUMENT for {label}: {err}"
        );
    }
    Ok(())
}
