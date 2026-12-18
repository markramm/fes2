use fes2_engine::sha256::sha256_bytes_hex;
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
#[cfg(unix)]
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn run_fes(
    cwd: &Path,
    args: &[&str],
    stdin_payload: Option<&str>,
) -> Result<(i32, Value, String), String> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes2"));
    cmd.env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .arg("--format")
        .arg("json")
        .args(args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().map_err(|e| format!("spawn failed: {e}"))?;
    if let Some(payload) = stdin_payload {
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(payload.as_bytes())
                .map_err(|e| format!("stdin write failed: {e}"))?;
        }
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("wait failed: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let parsed = serde_json::from_str::<Value>(&stdout)
        .or_else(|_| serde_json::from_str::<Value>(&stderr))
        .unwrap_or(Value::Null);
    Ok((code, parsed, stderr))
}

fn run_fes_text(cwd: &Path, args: &[&str]) -> Result<(i32, String, String), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .arg("--format")
        .arg("text")
        .args(args)
        .output()
        .map_err(|e| format!("exec failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    ))
}

#[cfg(unix)]
fn raw_http_json(
    addr: std::net::SocketAddr,
    token: &str,
    path: &str,
    body: &Value,
) -> Result<(u16, Value), Box<dyn std::error::Error>> {
    let body_str = serde_json::to_string(body)?;
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_str}",
        body_str.len()
    );
    let mut stream = TcpStream::connect(addr)?;
    stream.write_all(req.as_bytes())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, body_part) = raw
        .split_once("\r\n\r\n")
        .ok_or("malformed HTTP response")?;
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let val: Value = serde_json::from_str(body_part).unwrap_or(Value::Null);
    Ok((status, val))
}

fn setup_claim_with_ocr_v1(
    tmp: &TempDir,
    kb_dir: &Path,
) -> Result<(String, String), Box<dyn std::error::Error>> {
    let kb_str = kb_dir.to_str().ok_or("non-utf8 path")?;
    let (c0, _, e0) = run_fes(
        tmp.path(),
        &["init", kb_str, "--template", "research"],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");

    let (c1, _, e1) = run_fes(
        kb_dir,
        &[
            "create",
            "-t",
            "claim",
            "--id",
            "c-filing",
            "--title",
            "Filing Claim",
            "--body",
            "Award amount is $42,000. ^b1",
        ],
        None,
    )?;
    assert_eq!(c1, 0, "create failed: {e1}");

    let pdf_path = tmp.path().join("award.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4\naward-binary-content\n")?;
    let (c_att, v_att, e_att) = run_fes(
        kb_dir,
        &[
            "artifact",
            "attach",
            pdf_path.to_str().ok_or("path")?,
            "--source-ref",
            "https://records.example.gov/award.pdf",
        ],
        None,
    )?;
    assert_eq!(c_att, 0, "attach failed: {e_att}");
    let src_hash = v_att["source_hash"]
        .as_str()
        .ok_or("missing source_hash")?
        .to_owned();
    assert_eq!(v_att["zero_copy"], false);
    assert_eq!(v_att["created_blobs"], 1);

    let ocr1_path = tmp.path().join("ocr-v1.txt");
    std::fs::write(&ocr1_path, "Header\nAward: $42,000\nFooter\n")?;
    let (c_l1, v_l1, e_l1) = run_fes(
        kb_dir,
        &[
            "artifact",
            "attach-layer",
            &src_hash,
            "--kind",
            "ocr-text",
            "--file",
            ocr1_path.to_str().ok_or("path")?,
            "--processor",
            "tesseract-4",
            "--verbatim-text-layer",
            "false",
        ],
        None,
    )?;
    assert_eq!(c_l1, 0, "attach-layer v1 failed: {e_l1}");
    let l1_hash = v_l1["layer_hash"]
        .as_str()
        .ok_or("missing layer_hash")?
        .to_owned();
    Ok((src_hash, l1_hash))
}

#[test]
fn cli_artifact_attach_layer_slice_staleness_and_lint_e2e() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("cli-art-kb");
    let (src_hash, l1_hash) = setup_claim_with_ocr_v1(&tmp, &kb_dir)?;

    // Slice OCR v1 layer via CLI.
    let (c_sl, v_sl, e_sl) = run_fes(
        &kb_dir,
        &["artifact", "slice", &l1_hash, "--locator", "lines:1-2"],
        None,
    )?;
    assert_eq!(c_sl, 0, "slice failed: {e_sl}");
    assert_eq!(v_sl["content"], "Header\nAward: $42,000");
    assert_eq!(v_sl["verbatim_text_layer"], false);

    // Anchor verification to (source_hash, l1_hash).
    let (c_ver, v_ver, e_ver) = run_fes(
        &kb_dir,
        &[
            "meta",
            "verify",
            "c-filing",
            "--target",
            "^b1",
            "--source",
            "https://records.example.gov/award.pdf",
            "--source-tier",
            "1A",
            "--source-hash",
            &src_hash,
            "--layer-hash",
            &l1_hash,
            "--locator",
            "line:2",
            "--note",
            "Verified from OCR v1",
        ],
        None,
    )?;
    assert_eq!(c_ver, 0, "meta verify failed: {e_ver}");
    assert_eq!(v_ver["epistemic"]["state"], "verified");

    // Re-attach newer OCR v2 -> flags c-filing stale!
    let ocr2_path = tmp.path().join("ocr-v2.txt");
    std::fs::write(&ocr2_path, "Header\nAward: $42,500\nFooter\n")?;
    let (c_l2, v_l2, e_l2) = run_fes(
        &kb_dir,
        &[
            "artifact",
            "attach-layer",
            &src_hash,
            "--kind",
            "ocr-text",
            "--file",
            ocr2_path.to_str().ok_or("path")?,
            "--processor",
            "tesseract-5",
            "--verbatim-text-layer",
            "false",
        ],
        None,
    )?;
    assert_eq!(c_l2, 0, "attach-layer v2 failed: {e_l2}");
    assert_eq!(v_l2["stale_entries"][0], "c-filing");

    let (c_ml, txt_ml, _) = run_fes_text(&kb_dir, &["meta", "list", "c-filing"])?;
    assert_eq!(c_ml, 0);
    assert!(txt_ml.contains("[STALE]"), "expected [STALE] in:\n{txt_ml}");

    // Tamper local raw blob -> `fes artifact verify` and `fes lint` both exit 1.
    let raw_hex = src_hash.trim_start_matches("sha256:");
    let blob_path = kb_dir
        .join(".kb/artifacts/blobs")
        .join(&raw_hex[..2])
        .join(raw_hex);
    std::fs::write(&blob_path, b"corrupted")?;

    let (c_av, v_av, _) = run_fes(&kb_dir, &["artifact", "verify"], None)?;
    assert_eq!(c_av, 1);
    assert_eq!(v_av["error_count"], 1);
    assert_eq!(v_av["issues"][0]["kind"], "hash_mismatch");

    let (c_lint, v_lint, _) = run_fes(&kb_dir, &["lint", "--rule", "artifact_integrity"], None)?;
    assert_eq!(c_lint, 1);
    assert_eq!(v_lint["error_count"], 1);
    assert_eq!(v_lint["findings"][0]["rule"], "artifact_integrity");
    Ok(())
}

#[test]
fn cli_zero_copy_proviso_ingest_from_stdin_and_verify() -> TestResult {
    let tmp = TempDir::new()?;
    let ws = tmp.path().join("ws");
    let kb_dir = ws.join("cases");
    let archive_dir = ws.join("proviso-store");
    std::fs::create_dir_all(&archive_dir)?;

    let (c0, _, e0) = run_fes(
        tmp.path(),
        &[
            "init",
            kb_dir.to_str().ok_or("path")?,
            "--template",
            "research",
        ],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");
    std::fs::write(
        ws.join(".fes2-library.toml"),
        concat!(
            "library = \"cases-lib\"\n",
            "[kbs]\n",
            "cases = \"cases\"\n",
            "[archives.proviso]\n",
            "path = \"proviso-store\"\n",
            "kind = \"proviso_manifest\"\n",
        ),
    )?;

    let raw_bytes = b"RAW-FILING-DATA";
    let ext_bytes = b"Line 1\nLine 2 key finding\nLine 3\n";
    let raw_hex = sha256_bytes_hex(raw_bytes);
    let ext_hex = sha256_bytes_hex(ext_bytes);
    std::fs::write(archive_dir.join("filing.pdf"), raw_bytes)?;
    std::fs::write(archive_dir.join("filing.txt"), ext_bytes)?;
    std::fs::write(
        archive_dir.join("MANIFEST-proviso.txt"),
        format!(
            "#timestamp\tstored_name\tsha256\tbytes\tmethod\turl\n\
             2026-05-01T00:00:00Z\tfiling.pdf\t{raw_hex}\t{}\tpdf#cap=c1\thttps://sec.example.gov/filing.pdf\n\
             2026-05-01T00:00:01Z\tfiling.txt\t{ext_hex}\t{}\tpdf:extracted#cap=c1\thttps://sec.example.gov/filing.pdf\n",
            raw_bytes.len(),
            ext_bytes.len()
        ),
    )?;

    let proviso_json = format!(
        r#"{{"outcome":"Hit","target":"https://sec.example.gov/filing.pdf","raw_sha256":"{raw_hex}","archived":{{"raw":{{"sha256":"{raw_hex}"}},"extracted":{{"sha256":"{ext_hex}"}}}},"provenance":{{"verbatim_text_layer":true,"extractor":"pypdf"}}}}"#
    );
    let (c_ing, v_ing, e_ing) = run_fes(
        &ws,
        &["artifact", "ingest", "--from-proviso", "-", "-k", "cases"],
        Some(&proviso_json),
    )?;
    assert_eq!(c_ing, 0, "ingest failed: {e_ing}");
    assert_eq!(v_ing["zero_copy"], true);
    assert_eq!(v_ing["created_blobs"], 0);
    assert!(!kb_dir.join(".kb/artifacts/blobs").exists());

    let (c_sl, v_sl, e_sl) = run_fes(
        &ws,
        &["artifact", "slice", &ext_hex, "line:2", "-k", "cases"],
        None,
    )?;
    assert_eq!(c_sl, 0, "slice failed: {e_sl}");
    assert_eq!(v_sl["content"], "Line 2 key finding");

    let (c_av, txt_av, _) = run_fes_text(&ws, &["artifact", "verify"])?;
    assert_eq!(c_av, 0);
    assert!(txt_av.contains("verified=2 errors=0"), "got:\n{txt_av}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn daemon_rpc_artifact_ops_and_mcp_15_tool_invariant() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("daemon-art-kb");
    let (c0, _, e0) = run_fes(
        tmp.path(),
        &[
            "init",
            kb_dir.to_str().ok_or("path")?,
            "--template",
            "research",
        ],
        None,
    )?;
    assert_eq!(c0, 0, "init failed: {e0}");

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    // 1. Inline layer attach + slice + verify over HTTP /api/v2/rpc.
    let src_hex = "b".repeat(64);
    let (st_att, env_att) = raw_http_json(
        addr,
        &tok,
        "/api/v2/rpc",
        &json!({
            "op": "artifact_attach_layer",
            "params": {
                "source_hash": format!("sha256:{src_hex}"),
                "layer_kind": "extracted_text",
                "content": "row-1\nrow-2-target\nrow-3\n",
                "verbatim_text_layer": true
            }
        }),
    )?;
    assert_eq!(st_att, 200, "env={env_att}");
    assert_eq!(env_att["ok"], true);
    assert_eq!(env_att["kind"], "artifact_attach");
    let layer_hash = env_att["result"]["layer_hash"]
        .as_str()
        .ok_or("missing layer_hash")?
        .to_owned();

    let (st_sl, env_sl) = raw_http_json(
        addr,
        &tok,
        "/api/v2/rpc",
        &json!({
            "op": "artifact_slice",
            "params": {
                "hash": layer_hash,
                "locator": "line:2"
            }
        }),
    )?;
    assert_eq!(st_sl, 200, "env={env_sl}");
    assert_eq!(env_sl["ok"], true);
    assert_eq!(env_sl["result"]["content"], "row-2-target");

    let (st_v, env_v) = raw_http_json(
        addr,
        &tok,
        "/api/v2/rpc",
        &json!({ "op": "artifact_verify", "params": {} }),
    )?;
    assert_eq!(st_v, 200, "env={env_v}");
    assert_eq!(env_v["ok"], true);
    assert_eq!(env_v["result"]["error_count"], 0);

    // 2. MCP tool surface remains strictly at 15 static tools (ADR-0003).
    let (st_mcp, mcp_val) = raw_http_json(
        addr,
        &tok,
        "/mcp",
        &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
    )?;
    assert_eq!(st_mcp, 200, "mcp={mcp_val}");
    let tools = mcp_val["result"]["tools"]
        .as_array()
        .ok_or("missing MCP tools array")?;
    assert_eq!(tools.len(), 15, "MCP must remain strictly 15 static tools");

    daemon.shutdown();
    Ok(())
}
