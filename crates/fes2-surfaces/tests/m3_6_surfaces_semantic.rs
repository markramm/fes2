#![allow(clippy::unwrap_used)]

#[cfg(all(unix, feature = "semantic"))]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
#[cfg(feature = "semantic")]
use serde_json::{json, Value};
#[cfg(all(unix, feature = "semantic"))]
use std::io::Read;
#[cfg(feature = "semantic")]
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(all(unix, feature = "semantic"))]
use std::time::Duration;
use tempfile::TempDir;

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

#[cfg(unix)]
#[cfg(feature = "semantic")]
fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> Result<(u16, String), String> {
    let mut stream = daemon
        .open_http_pair_stream()
        .map_err(|e| format!("http pair connect: {e}"))?;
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

fn init_sample_kb(root: &Path, cache: &Path) {
    assert_eq!(
        run_fes(
            root,
            cache,
            &["init", root.to_str().unwrap(), "--template", "notes"],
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
                "--id",
                "n-1",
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
}

#[cfg(not(feature = "semantic"))]
#[test]
fn cli_without_semantic_feature_allows_lexical_and_refuses_semantic_embed() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    init_sample_kb(&kb_dir, &cache_dir);

    let (lex_code, lex_out, _) = run_fes(
        &kb_dir,
        &cache_dir,
        &["--json", "query", "conduit", "--mode", "lexical"],
        None,
    )
    .unwrap();
    assert_eq!(lex_code, 0, "lexical failed: {lex_out}");

    let (sem_code, _, sem_err) = run_fes(
        &kb_dir,
        &cache_dir,
        &["--json", "query", "conduit", "--mode", "semantic"],
        None,
    )
    .unwrap();
    assert_eq!(sem_code, 2, "expected InvalidArgument exit 2: {sem_err}");

    let (emb_code, _, emb_err) =
        run_fes(&kb_dir, &cache_dir, &["--json", "sync", "--embed"], None).unwrap();
    assert_eq!(emb_code, 2, "expected InvalidArgument exit 2: {emb_err}");
}

#[cfg(feature = "semantic")]
#[test]
fn cli_http_and_mcp_parity_for_sync_embed_semantic_hybrid_and_rerank() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    init_sample_kb(&kb_dir, &cache_dir);

    verify_cli_semantic_parity(&kb_dir, &cache_dir);
    #[cfg(unix)] // the HTTP pair stream is a Unix socket
    verify_http_semantic_parity(tmp.path(), &kb_dir);
    verify_mcp_semantic_parity(&kb_dir, &cache_dir);
}

#[cfg(feature = "semantic")]
fn verify_cli_semantic_parity(kb_dir: &Path, cache_dir: &Path) {
    let (u_code, u_out, u_err) = run_fes(
        kb_dir,
        cache_dir,
        &["--json", "query", "conduit", "--mode", "semantic"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(u_code, 0, "stderr: {u_err}");
    let u_json: Value = serde_json::from_str(&u_out).unwrap();
    assert_eq!(u_json["match_verdict"], "weak");
    assert!(!u_json["not_searched"].as_array().unwrap().is_empty());

    let (s_code, s_out, s_err) = run_fes(
        kb_dir,
        cache_dir,
        &["--json", "sync", "--embed"],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(s_code, 0, "stderr: {s_err}");
    let s_json: Value = serde_json::from_str(&s_out).unwrap();
    assert_eq!(s_json["entries_embedded"], 1);
    assert_eq!(s_json["chunks_embedded"], 1);

    let (h_code, h_out, h_err) = run_fes(
        kb_dir,
        cache_dir,
        &[
            "--json",
            "query",
            "municipal conduit bond",
            "--mode",
            "hybrid",
            "--rerank",
        ],
        Some("hash"),
    )
    .unwrap();
    assert_eq!(h_code, 0, "stderr: {h_err}");
    let h_json: Value = serde_json::from_str(&h_out).unwrap();
    assert_eq!(h_json["match_verdict"], "strong");
    assert_eq!(h_json["total"], 1);
    let basis = h_json["match_basis"].as_array().unwrap();
    assert!(basis.iter().any(|v| v == "semantic_cosine"));
    assert!(basis.iter().any(|v| v == "cross_encoder_rerank"));
}

#[cfg(unix)]
#[cfg(feature = "semantic")]
fn verify_http_semantic_parity(tmp_root: &Path, kb_dir: &Path) {
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.to_path_buf(),
        cache_dir: Some(tmp_root.join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp_root.join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let (disc_st, disc_body) = http_exchange(
        &daemon,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )
    .unwrap();
    assert_eq!(disc_st, 200);
    let disc: Value = serde_json::from_str(&disc_body).unwrap();
    assert!(disc["rpc_ops"]["query"]["params"].get("mode").is_some());
    assert!(disc["rpc_ops"]["query"]["params"].get("rerank").is_some());
    assert!(disc["rpc_ops"]["sync"]["params"].get("embed").is_some());

    let rpc_body = json!({
        "op": "query",
        "params": {
            "text": "conduit",
            "mode": "lexical"
        }
    })
    .to_string();
    let (rpc_st, rpc_resp_body) = http_exchange(
        &daemon,
        &format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rpc_body.len(),
            rpc_body
        ),
    )
    .unwrap();
    assert_eq!(rpc_st, 200);
    let rpc_val: Value = serde_json::from_str(&rpc_resp_body).unwrap();
    assert_eq!(rpc_val["ok"], true);
    assert_eq!(rpc_val["result"]["total"], 1);
    daemon.shutdown();
}

#[cfg(feature = "semantic")]
fn verify_mcp_semantic_parity(kb_dir: &Path, cache_dir: &Path) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(kb_dir)
        .arg("mcp")
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_EMBEDDER", "hash")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        for req in [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_query","arguments":{"text":"municipal conduit bond","mode":"hybrid","rerank":true}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_query","arguments":{"text":"conduit","mode":"bogus"}}}),
        ] {
            writeln!(sin, "{req}").unwrap();
        }
    }
    let mcp_out = child.wait_with_output().unwrap();
    assert_eq!(mcp_out.status.code(), Some(0));
    let resps: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 3);

    let tools = resps[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "ADR-0003 15-tool MCP contract violated");
    let kb_query_props = tools.iter().find(|t| t["name"] == "kb_query").unwrap()["inputSchema"]
        ["properties"]
        .as_object()
        .unwrap();
    assert!(kb_query_props["mode"]["description"].is_string());
    assert!(kb_query_props["rerank"]["description"].is_string());

    assert_eq!(resps[1]["result"]["isError"], false);
    assert_eq!(resps[1]["result"]["structuredContent"]["total"], 1);
    assert_eq!(
        resps[1]["result"]["structuredContent"]["match_verdict"],
        "strong"
    );
    assert_eq!(resps[2]["result"]["isError"], true);
}
