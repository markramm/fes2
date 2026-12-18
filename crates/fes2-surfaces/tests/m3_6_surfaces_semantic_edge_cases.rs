#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

struct ChildKillGuard(Child);

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn run_fes(
    cwd: &Path,
    cache: &Path,
    args: &[&str],
    embedder: Option<&str>,
) -> Result<(i32, String, String), String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(emb) = embedder {
        cmd.env("FES2_EMBEDDER", emb);
    }
    let out = cmd.output().map_err(|e| format!("spawn failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn init_two_kb_library(root: &Path, cache: &Path) {
    let alpha = root.join("alpha");
    let beta = root.join("beta");
    for (dir, name) in [(&alpha, "alpha"), (&beta, "beta")] {
        assert_eq!(
            run_fes(
                root,
                cache,
                &[
                    "init",
                    dir.to_str().unwrap(),
                    "--name",
                    name,
                    "--template",
                    "notes"
                ],
                None
            )
            .unwrap()
            .0,
            0
        );
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"surf-lib\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();
    assert_eq!(
        run_fes(
            root,
            cache,
            &[
                "create",
                "-k",
                "alpha",
                "--id",
                "a-1",
                "--title",
                "Municipal conduit bond",
                "--body",
                "Tax-exempt municipal conduit bond financing memorandum."
            ],
            None
        )
        .unwrap()
        .0,
        0
    );
    assert_eq!(
        run_fes(
            root,
            cache,
            &[
                "create",
                "-k",
                "beta",
                "--id",
                "b-1",
                "--title",
                "Municipal conduit secondary",
                "--body",
                "Secondary municipal conduit bond docket."
            ],
            None
        )
        .unwrap()
        .0,
        0
    );
}

fn tcp_http_exchange(addr: &str, req_raw: &str) -> Result<(u16, String), String> {
    let mut stream = TcpStream::connect(addr).map_err(|e| format!("connect {addr}: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(req_raw.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status line: {hdrs}"))?;
    Ok((status, body.to_owned()))
}

fn post_json(addr: &str, path: &str, tok: &str, body_val: &Value) -> (u16, Value) {
    let body = body_val.to_string();
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let (st, raw) = tcp_http_exchange(addr, &req).unwrap();
    (st, serde_json::from_str(&raw).unwrap())
}

#[cfg(feature = "semantic")]
#[test]
fn cli_semantic_hybrid_rerank_formats_and_kb_scoped_sync_embed() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    init_two_kb_library(root, &cache);

    let (sh_code, sh_out, _) = run_fes(root, &cache, &["sync", "--help"], None).unwrap();
    assert_eq!(sh_code, 0);
    assert!(sh_out.contains("--embed"));
    assert!(sh_out.contains("FES2_MODEL_CACHE_DIR"));

    let (qh_code, qh_out, _) = run_fes(root, &cache, &["query", "--help"], None).unwrap();
    assert_eq!(qh_code, 0);
    assert!(qh_out.contains("--mode"));
    assert!(qh_out.contains("lexical"));
    assert!(qh_out.contains("semantic"));
    assert!(qh_out.contains("hybrid"));
    assert!(qh_out.contains("--rerank"));
    assert!(qh_out.contains("logits"));

    let (s_code, s_out, s_err) = run_fes(
        root,
        &cache,
        &["--json", "sync", "--embed", "--kb", "alpha"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(s_code, 0, "stderr: {s_err}");
    let s_json: Value = serde_json::from_str(&s_out).unwrap();
    assert_eq!(s_json["kbs_synced"], json!(["alpha"]));
    assert_eq!(s_json["entries_embedded"], 1);
    assert_eq!(s_json["chunks_embedded"], 1);

    let (st_code, st_out, _) = run_fes(
        root,
        &cache,
        &["--format", "text", "sync", "--embed", "--kb", "alpha"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(st_code, 0);
    assert!(st_out.contains("synced [alpha]:"));
    assert!(st_out.contains("skipped=1"));

    let (h_code, h_out, h_err) = run_fes(
        root,
        &cache,
        &["--json", "query", "conduit", "--mode", "hybrid", "--rerank"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(h_code, 0, "stderr: {h_err}");
    let h_json: Value = serde_json::from_str(&h_out).unwrap();
    assert_eq!(h_json["match_verdict"], "weak");
    assert!(h_json["not_searched"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap_or("").contains("beta")));

    assert_cli_text_markdown_and_bad_mode(root, &cache);
}

#[cfg(feature = "semantic")]
fn assert_cli_text_markdown_and_bad_mode(root: &Path, cache: &Path) {
    let (txt_code, txt_out, _) = run_fes(
        root,
        cache,
        &[
            "--format",
            "text",
            "query",
            "municipal conduit bond",
            "--mode",
            "semantic",
            "--rerank",
            "-k",
            "alpha",
        ],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(txt_code, 0);
    assert!(txt_out.contains("match=strong"));
    assert!(txt_out.contains("alpha:a-1"));
    assert!(txt_out.contains("Tax-exempt municipal conduit bond"));

    let (md_code, md_out, _) = run_fes(
        root,
        cache,
        &[
            "--format",
            "markdown",
            "query",
            "municipal conduit bond",
            "--mode",
            "hybrid",
            "--rerank",
            "-k",
            "alpha",
        ],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(md_code, 0);
    assert!(md_out.contains("## Query Results"));
    assert!(md_out.contains("Match: `strong`"));
    assert!(md_out.contains("| `alpha:a-1` |"));

    let (bad_code, _, _) = run_fes(
        root,
        cache,
        &["--json", "query", "conduit", "--mode", "bogus"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(bad_code, 2);
}

fn spawn_serve_hash(
    root: &Path,
    cache: &Path,
    tok_file: &Path,
) -> (ChildKillGuard, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(root)
        .arg("--jsonl")
        .arg("serve")
        .arg("--bind")
        .arg("127.0.0.1:0")
        .arg("--token-file")
        .arg(tok_file)
        .env("FES2_CACHE_DIR", cache)
        .env("FES2_EMBEDDER", "hash")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut line = String::new();
    BufReader::new(stdout).read_line(&mut line).unwrap();
    let guard = ChildKillGuard(child);
    let info: Value = serde_json::from_str(&line).unwrap();
    let url = info["url"].as_str().unwrap().to_owned();
    let addr = url.strip_prefix("http://").unwrap().to_owned();
    let tok = std::fs::read_to_string(tok_file).unwrap().trim().to_owned();
    (guard, addr, tok)
}

#[cfg(feature = "semantic")]
#[test]
fn http_rpc_and_mcp_semantic_hybrid_rerank_and_sync_embed_parity() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    let tok_file = root.join("serve.token");
    init_two_kb_library(root, &cache);

    let (_guard, addr, tok) = spawn_serve_hash(root, &cache, &tok_file);

    let (disc_st, disc_raw) = tcp_http_exchange(
        &addr,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(disc_st, 200);
    let disc: Value = serde_json::from_str(&disc_raw).unwrap();
    assert!(disc["rpc_ops"]["query"]["params"].get("mode").is_some());
    assert!(disc["rpc_ops"]["query"]["params"].get("rerank").is_some());
    assert!(disc["rpc_ops"]["sync"]["params"].get("embed").is_some());

    let (sync_st, sync_res) = post_json(
        &addr,
        "/api/v2/rpc",
        &tok,
        &json!({"op": "sync", "params": {"kb": "alpha", "embed": true}}),
    );
    assert_eq!(sync_st, 200);
    assert_eq!(sync_res["ok"], true);
    assert_eq!(sync_res["result"]["kbs_synced"], json!(["alpha"]));
    assert_eq!(sync_res["result"]["entries_embedded"], 1);

    for mode in ["semantic", "hybrid"] {
        let (q_st, q_res) = post_json(
            &addr,
            "/api/v2/rpc",
            &tok,
            &json!({
                "op": "query",
                "params": {
                    "kbs": ["alpha"],
                    "text": "municipal conduit bond",
                    "mode": mode,
                    "rerank": true
                }
            }),
        );
        assert_eq!(q_st, 200);
        assert_eq!(q_res["ok"], true);
        assert_eq!(q_res["result"]["match_verdict"], "strong");
        let basis = q_res["result"]["match_basis"].as_array().unwrap();
        assert!(basis.iter().any(|v| v == "semantic_cosine"));
        assert!(basis.iter().any(|v| v == "cross_encoder_rerank"));
    }

    let (list_st, list_res) = post_json(
        &addr,
        "/mcp",
        &tok,
        &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    );
    assert_eq!(list_st, 200);
    let tools = list_res["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "ADR-0003 15-tool invariant");
    assert!(!tools.iter().any(|t| t["name"] == "kb_sync"));

    let (mcp_sem_st, mcp_sem) = post_json(
        &addr,
        "/mcp",
        &tok,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_query","arguments":{"kbs":["alpha"],"text":"municipal conduit bond","mode":"semantic","rerank":true}}}),
    );
    assert_eq!(mcp_sem_st, 200);
    assert_eq!(mcp_sem["result"]["isError"], false);
    assert_eq!(
        mcp_sem["result"]["structuredContent"]["match_verdict"],
        "strong"
    );

    let (mcp_sync_st, mcp_sync) = post_json(
        &addr,
        "/mcp",
        &tok,
        &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_sync","arguments":{"embed":true}}}),
    );
    assert_eq!(mcp_sync_st, 200);
    assert_eq!(mcp_sync["result"]["isError"], true);
}

#[cfg(not(feature = "semantic"))]
#[test]
fn no_default_features_refuses_semantic_rerank_and_embed_across_cli_http_and_mcp() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    init_two_kb_library(root, &cache);

    for args in [
        vec!["--json", "query", "conduit", "--mode", "semantic"],
        vec!["--json", "query", "conduit", "--mode", "hybrid"],
        vec![
            "--json", "query", "conduit", "--mode", "semantic", "--rerank",
        ],
        vec![
            "--json", "query", "conduit", "--mode", "lexical", "--rerank",
        ],
        vec!["--json", "sync", "--embed"],
    ] {
        let (code, _, err) = run_fes(root, &cache, &args, None).unwrap();
        assert_eq!(code, 2, "expected exit 2 for {args:?}, stderr: {err}");
        let err_json: Value = serde_json::from_str(&err).unwrap();
        assert_eq!(err_json["error"]["code"], "INVALID_ARGUMENT");
    }

    let tok_file = root.join("serve.token");
    let (_guard, addr, tok) = spawn_serve_hash(root, &cache, &tok_file);
    for rpc in [
        json!({"op": "query", "params": {"text": "conduit", "mode": "semantic", "rerank": true}}),
        json!({"op": "sync", "params": {"embed": true}}),
    ] {
        let (st, res) = post_json(&addr, "/api/v2/rpc", &tok, &rpc);
        assert_eq!(st, 200);
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "INVALID_ARGUMENT");
    }

    let (mcp_st, mcp_res) = post_json(
        &addr,
        "/mcp",
        &tok,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kb_query",
                "arguments": { "text": "conduit", "mode": "semantic", "rerank": true }
            }
        }),
    );
    assert_eq!(mcp_st, 200);
    assert_eq!(mcp_res["result"]["isError"], true);
    let txt = mcp_res["result"]["content"][0]["text"].as_str().unwrap();
    assert!(txt.contains("INVALID_ARGUMENT"));
    assert!(txt.contains("'mode': 'lexical'"), "MCP text:\n{txt}");
    assert!(txt.contains("'rerank'"), "MCP text:\n{txt}");
}
