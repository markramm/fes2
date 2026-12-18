#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

const KB_YAML: &str = r#"
version: 2
name: surface-body
types:
  note:
    default_path: "notes/{id}.md"
    fields:
      status:
        type: select
        options: [draft, active]
        default: draft
"#;

fn setup_kb(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), KB_YAML).unwrap();
    (kb_dir, cache_dir)
}

fn run_fes_with_stdin(
    cwd: &Path,
    cache: &Path,
    args: &[&str],
    stdin_payload: Option<&str>,
) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C")
        .arg(cwd)
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_NO_DAEMON", "1")
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_payload {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn run_fes_json(cwd: &Path, cache: &Path, args: &[&str], stdin_payload: Option<&str>) -> Value {
    let (code, stdout, stderr) = run_fes_with_stdin(cwd, cache, args, stdin_payload);
    assert_eq!(code, 0, "args={args:?} stderr={stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn write_editor_entry(kb_dir: &Path) -> PathBuf {
    let entry_path = kb_dir.join("notes/editor-1.md");
    std::fs::create_dir_all(entry_path.parent().unwrap()).unwrap();
    std::fs::write(
        &entry_path,
        concat!(
            "---\n",
            "# Frontmatter comment preserved verbatim\n",
            "id: editor-1\n",
            "title: 'Editor Entry'\n",
            "type: note\n",
            "status: draft\n",
            "---\n",
            "\n",
            "# Editor Entry\n",
            "\n",
            "Original body.\n",
        ),
    )
    .unwrap();
    entry_path
}

#[test]
fn cli_patch_replace_body_file_stdin_and_disjoint_layer_cas() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    let entry_path = write_editor_entry(&kb_dir);

    let got = run_fes_json(&kb_dir, &cache_dir, &["--json", "get", "editor-1"], None);
    let fm_hash_1 = got["frontmatter_hash"].as_str().unwrap().to_owned();
    let body_hash_1 = got["body_hash"].as_str().unwrap().to_owned();
    assert!(fm_hash_1.starts_with("blake3:"));
    assert!(body_hash_1.starts_with("blake3:"));

    let agent_res = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "patch",
            "editor-1",
            "--expect-frontmatter-hash",
            &fm_hash_1,
            "--set",
            "status=active",
        ],
        None,
    );
    assert_eq!(agent_res["changed"], true);
    assert_eq!(agent_res["changed_layers"], json!(["frontmatter"]));

    let body_file = tmp.path().join("draft.md");
    let body_v2 = "\nLead prose above H1.\n\n# Editor Entry\n\nSaved from file.\n";
    std::fs::write(&body_file, body_v2).unwrap();
    let human_file_res = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "patch",
            "editor-1",
            "--expect-body-hash",
            &body_hash_1,
            "--replace-body",
            body_file.to_str().unwrap(),
        ],
        None,
    );
    assert_eq!(human_file_res["changed"], true);
    assert_eq!(human_file_res["changed_layers"], json!(["body"]));
    let body_hash_2 = human_file_res["body_hash"].as_str().unwrap().to_owned();

    let body_v3 = "\n# Editor Entry\n\nPiped from stdin.\n";
    let human_stdin_res = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "patch",
            "editor-1",
            "--expect-body-hash",
            &body_hash_2,
            "--replace-body",
            "-",
        ],
        Some(body_v3),
    );
    assert_eq!(human_stdin_res["changed"], true);
    assert_eq!(human_stdin_res["changed_layers"], json!(["body"]));

    let on_disk = std::fs::read_to_string(&entry_path).unwrap();
    assert!(on_disk.contains("# Frontmatter comment preserved verbatim"));
    assert!(on_disk.contains("status: active"));
    assert!(on_disk.ends_with(body_v3));

    assert_cli_body_conflict(&kb_dir, &cache_dir, &body_hash_1, &human_stdin_res);
}

fn assert_cli_body_conflict(kb_dir: &Path, cache_dir: &Path, stale_hash: &str, latest: &Value) {
    let (code, _stdout, stderr) = run_fes_with_stdin(
        kb_dir,
        cache_dir,
        &[
            "--json",
            "patch",
            "editor-1",
            "--expect-body-hash",
            stale_hash,
            "--replace-body",
            "-",
        ],
        Some("\nConflicting draft.\n"),
    );
    assert_eq!(code, 1);
    let err_val: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(err_val["error"]["code"], "CONFLICT");
    assert_eq!(err_val["error"]["current_hash"], latest["content_hash"]);
    assert_eq!(err_val["error"]["current_body_hash"], latest["body_hash"]);
    assert_eq!(
        err_val["error"]["current_frontmatter_hash"],
        latest["frontmatter_hash"]
    );
}

#[test]
fn mcp_kb_patch_supports_replace_body_and_disjoint_layer_cas() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "create",
            "--id",
            "mcp-doc",
            "--title",
            "MCP Doc",
            "--body",
            "Initial MCP body.",
        ],
        None,
    );
    let initial = run_fes_json(&kb_dir, &cache_dir, &["--json", "get", "mcp-doc"], None);
    let fm_hash = initial["frontmatter_hash"].as_str().unwrap().to_owned();
    let body_hash = initial["body_hash"].as_str().unwrap().to_owned();

    let messages = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
        json!({
            "jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{
                "name":"kb_patch",
                "arguments":{
                    "id":"mcp-doc",
                    "expect_frontmatter_hash": fm_hash,
                    "ops":[{"op":"set","field":"status","value":"active"}]
                }
            }
        }),
        json!({
            "jsonrpc":"2.0","id":3,"method":"tools/call",
            "params":{
                "name":"kb_patch",
                "arguments":{
                    "id":"mcp-doc",
                    "expect_body_hash": body_hash,
                    "ops":[{"op":"replace_body","content":"\n# MCP Doc\n\nReplaced via MCP.\n"}]
                }
            }
        }),
        json!({
            "jsonrpc":"2.0","id":4,"method":"tools/call",
            "params":{
                "name":"kb_patch",
                "arguments":{
                    "id":"mcp-doc",
                    "expect_body_hash": body_hash,
                    "ops":[{"op":"replace_body","content":"\nStale MCP edit.\n"}]
                }
            }
        }),
    ];
    let stdin_ndjson = messages
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";

    let (code, stdout, stderr) =
        run_fes_with_stdin(&kb_dir, &cache_dir, &["mcp"], Some(&stdin_ndjson));
    assert_eq!(code, 0, "mcp stderr={stderr}");
    let resps: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 4);

    assert_eq!(resps[1]["result"]["isError"], false);
    assert_eq!(
        resps[1]["result"]["structuredContent"]["changed_layers"],
        json!(["frontmatter"])
    );

    assert_eq!(resps[2]["result"]["isError"], false);
    let body_sc = &resps[2]["result"]["structuredContent"];
    assert_eq!(body_sc["changed"], true);
    assert_eq!(body_sc["changed_layers"], json!(["body"]));

    // Stale body hash fails with structured conflict metadata in content[0].text JSON.
    assert_eq!(resps[3]["result"]["isError"], true);
    let err_text = resps[3]["result"]["content"][0]["text"].as_str().unwrap();
    let err_sc: Value = serde_json::from_str(err_text).unwrap();
    assert_eq!(err_sc["code"], "CONFLICT");
    assert_eq!(err_sc["current_hash"], body_sc["content_hash"]);
    assert_eq!(err_sc["current_body_hash"], body_sc["body_hash"]);
    assert_eq!(
        err_sc["current_frontmatter_hash"],
        body_sc["frontmatter_hash"]
    );
}

#[cfg(unix)]
fn raw_http_rpc(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    token: &str,
    body_val: &Value,
) -> (u16, Value) {
    let body = body_val.to_string();
    let raw_req = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = daemon.open_http_pair_stream().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(raw_req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut resp = String::new();
    stream.read_to_string(&mut resp).unwrap();
    let (hdrs, resp_body) = resp.split_once("\r\n\r\n").unwrap();
    let status = hdrs
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, serde_json::from_str(resp_body).unwrap())
}

#[cfg(unix)]
#[test]
fn http_rpc_supports_replace_body_disjoint_cas_and_structured_conflict_hashes() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_kb(&tmp);
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "--json",
            "create",
            "--id",
            "rpc-doc",
            "--title",
            "RPC Doc",
            "--body",
            "Original RPC prose.",
        ],
        None,
    );

    let cfg = DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(cache_dir.clone()),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    };
    let daemon = start_daemon(cfg).unwrap();
    let token = daemon.token().to_owned();

    let (st_get, get_val) = raw_http_rpc(
        &daemon,
        &token,
        &json!({"op": "get", "params": {"id": "rpc-doc"}}),
    );
    assert_eq!(st_get, 200);
    let fm_hash = get_val["result"]["frontmatter_hash"]
        .as_str()
        .unwrap()
        .to_owned();
    let body_hash = get_val["result"]["body_hash"].as_str().unwrap().to_owned();

    // Agent frontmatter patch over HTTP RPC.
    let (st_fm, fm_val) = raw_http_rpc(
        &daemon,
        &token,
        &json!({
            "op": "patch",
            "params": {
                "id": "rpc-doc",
                "expect_frontmatter_hash": fm_hash,
                "ops": [{"Set": {"field": "status", "value": "active"}}]
            }
        }),
    );
    assert_eq!(st_fm, 200);
    assert_eq!(fm_val["result"]["changed_layers"], json!(["frontmatter"]));

    // Human ReplaceBody over HTTP RPC with pre-agent expect_body_hash succeeds!
    let (st_body, body_val) = raw_http_rpc(
        &daemon,
        &token,
        &json!({
            "op": "patch",
            "params": {
                "id": "rpc-doc",
                "expect_body_hash": body_hash,
                "ops": [{"ReplaceBody": {"content": "\n# RPC Doc\n\nSaved via HTTP RPC.\n"}}]
            }
        }),
    );
    assert_eq!(st_body, 200);
    assert_eq!(body_val["result"]["changed"], true);
    assert_eq!(body_val["result"]["changed_layers"], json!(["body"]));

    // Conflicting ReplaceBody over HTTP RPC returns canonical RpcEnvelope failure with structured hashes.
    let (st_conf, conf_val) = raw_http_rpc(
        &daemon,
        &token,
        &json!({
            "op": "patch",
            "params": {
                "id": "rpc-doc",
                "expect_body_hash": body_hash,
                "ops": [{"ReplaceBody": {"content": "\nStale RPC edit.\n"}}]
            }
        }),
    );
    assert_eq!(st_conf, 200);
    assert_eq!(conf_val["ok"], false);
    assert_eq!(conf_val["error"]["code"], "CONFLICT");
    assert_eq!(
        conf_val["error"]["current_hash"],
        body_val["result"]["content_hash"]
    );
    assert_eq!(
        conf_val["error"]["current_body_hash"],
        body_val["result"]["body_hash"]
    );
    assert_eq!(
        conf_val["error"]["current_frontmatter_hash"],
        body_val["result"]["frontmatter_hash"]
    );

    daemon.shutdown();
}
