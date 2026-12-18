#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

fn run_fes(cwd: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C").arg(cwd).args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn seed_two_kb_cli_fixture(root: &Path, cache: &Path) {
    for name in ["alpha", "beta", "gamma"] {
        let dir = root.join(name);
        let (code, _, err) = run_fes(
            root,
            &[("FES2_CACHE_DIR", cache.to_str().unwrap())],
            &["init", dir.to_str().unwrap(), "--template", "notes"],
        );
        assert_eq!(code, 0, "init stderr: {err}");
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"cli-multi\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\ngamma = \"gamma\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("beta/beta-doc.md"),
        "---\nid: beta-doc\ntitle: Beta Doc\ntype: note\n---\n\nBeta body.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("beta/dup.md"),
        "---\nid: dup\ntitle: Dup Beta\ntype: note\n---\n\nDup.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("gamma/dup.md"),
        "---\nid: dup\ntitle: Dup Gamma\ntype: note\n---\n\nDup.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("alpha/a1.md"),
        "---\nid: a1\ntitle: A1\ntype: note\n---\n\nSee [[beta-doc|Beta]], [[dup]], and [[missing-doc]].\n",
    )
    .unwrap();
}

#[test]
fn cli_lint_summary_flags_work_across_text_json_and_markdown() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    seed_two_kb_cli_fixture(&root, &cache);
    let envs = [("FES2_CACHE_DIR", cache.to_str().unwrap())];

    let (hl_c, hl_out, _) = run_fes(&root, &envs, &["lint", "--help"]);
    assert_eq!(hl_c, 0);
    assert!(hl_out.contains("--summary"), "{hl_out}");

    let (l_code, l_json_raw, l_err) = run_fes(
        &root,
        &envs,
        &[
            "lint",
            "--rule",
            "broken_link",
            "--limit",
            "1",
            "--summary",
            "--json",
        ],
    );
    assert_eq!(l_code, 1, "stderr: {l_err}");
    let l_json: Value = serde_json::from_str(&l_json_raw).unwrap();
    assert_eq!(l_json["truncated"], true);
    assert_eq!(l_json["summary"], true);
    assert_eq!(l_json["findings"].as_array().unwrap().len(), 1);
    assert_eq!(l_json["broken_links"]["total"], 3);
    assert_eq!(l_json["broken_links"]["unqualified_cross_kb"], 1);
    assert_eq!(l_json["broken_links"]["ambiguous_cross_kb"], 1);
    assert_eq!(l_json["broken_links"]["missing"], 1);
    assert_eq!(l_json["per_kb"]["alpha"]["broken_links"]["total"], 3);
    assert_eq!(l_json["per_kb"]["beta"]["broken_links"]["total"], 0);
    assert_eq!(l_json["per_kb"]["gamma"]["broken_links"]["total"], 0);

    let (ld_code, ld_out, _) = run_fes(
        &root,
        &envs,
        &["lint", "--rule", "broken_link", "--format", "text"],
    );
    assert_eq!(ld_code, 1);
    assert!(ld_out.contains("[unqualified_cross_kb]"), "{ld_out}");
    assert!(ld_out.contains("[ambiguous_cross_kb]"), "{ld_out}");
    assert!(ld_out.contains("[missing]"), "{ld_out}");
    assert!(ld_out.contains("hint:"), "{ld_out}");

    let (lt_code, lt_out, _) = run_fes(
        &root,
        &envs,
        &[
            "lint",
            "--rule",
            "broken_link",
            "--summary",
            "--format",
            "text",
        ],
    );
    assert_eq!(lt_code, 1);
    assert!(
        lt_out.contains(
            "broken_links: total=3 (missing=1, unqualified_cross_kb=1, ambiguous_cross_kb=1)"
        ),
        "{lt_out}"
    );
    assert!(lt_out.contains("kb alpha:"), "{lt_out}");
    assert!(lt_out.contains("kb beta:"), "{lt_out}");
    assert!(lt_out.contains("kb gamma:"), "{lt_out}");
    assert!(
        lt_out.contains("summary mode: 3 finding(s) omitted"),
        "{lt_out}"
    );
    assert!(!lt_out.contains("[ERROR]"), "{lt_out}");

    let (lm_code, lm_out, _) = run_fes(
        &root,
        &envs,
        &[
            "lint",
            "--rule",
            "broken_link",
            "--summary",
            "--format",
            "markdown",
        ],
    );
    assert_eq!(lm_code, 1);
    assert!(
        lm_out.contains("| KB | Checked | Errors | Warnings | Broken Links | Missing | Unqualified Cross-KB | Ambiguous Cross-KB |"),
        "{lm_out}"
    );
    assert!(
        lm_out.contains("| `alpha` | 1 | 3 | 0 | 3 | 1 | 1 | 1 |"),
        "{lm_out}"
    );
    assert!(!lm_out.contains("| ERROR |"), "{lm_out}");
}

#[test]
fn mcp_exposes_lint_summary_and_15_tools() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    seed_two_kb_cli_fixture(&root, &cache);

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(&root)
        .arg("mcp")
        .env("FES2_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        for req in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_lint","arguments":{"rules":["broken_link"],"summary":true,"limit":1}}}),
        ] {
            writeln!(sin, "{req}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let tools = lines[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15);
    let kb_lint_tool = tools
        .iter()
        .find(|t| t["name"] == "kb_lint")
        .expect("kb_lint tool in tools/list");
    assert_eq!(
        kb_lint_tool["inputSchema"]["properties"]["summary"]["type"],
        "boolean"
    );
    let lint_res = &lines[2]["result"];
    assert_eq!(lint_res["isError"], false);
    assert_eq!(lint_res["structuredContent"]["summary"], true);
    assert_eq!(lint_res["structuredContent"]["truncated"], true);
    assert_eq!(
        lint_res["structuredContent"]["findings"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(lint_res["structuredContent"]["broken_links"]["total"], 3);
    assert_eq!(
        lint_res["structuredContent"]["per_kb"]["alpha"]["broken_links"]["total"],
        3
    );
    let mcp_text = lint_res["content"][0]["text"].as_str().unwrap();
    assert!(mcp_text.contains("broken_links: total=3"), "{mcp_text}");
    assert!(mcp_text.contains("kb alpha:"), "{mcp_text}");
    assert!(!mcp_text.contains("[ERROR]"), "{mcp_text}");
}

#[cfg(unix)]
#[test]
fn http_discovery_and_rpc_expose_lint_summary() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    seed_two_kb_cli_fixture(&root, &cache);

    let daemon = start_daemon(DaemonConfig {
        cwd: root,
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let mut s1 = daemon.open_http_pair_stream().unwrap();
    s1.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s1.write_all(
        format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )
    .unwrap();
    let mut b1 = String::new();
    s1.read_to_string(&mut b1).unwrap();
    let (_, body1) = b1.split_once("\r\n\r\n").unwrap();
    let disc: Value = serde_json::from_str(body1).unwrap();
    assert_eq!(disc["rpc_ops"]["lint"]["params"]["summary"], false);
    assert!(disc["rpc_ops"].get("migrate").is_none());

    let rpc_req =
        json!({"op":"lint","params":{"rules":["broken_link"],"summary":true}}).to_string();
    let mut s2 = daemon.open_http_pair_stream().unwrap();
    s2.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s2.write_all(
        format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            rpc_req.len(),
            rpc_req
        )
        .as_bytes(),
    )
    .unwrap();
    let mut b2 = String::new();
    s2.read_to_string(&mut b2).unwrap();
    let (_, body2) = b2.split_once("\r\n\r\n").unwrap();
    let rpc_val: Value = serde_json::from_str(body2).unwrap();
    assert_eq!(rpc_val["ok"], true);
    assert_eq!(
        rpc_val["result"]["per_kb"]["alpha"]["broken_links"]["total"],
        3
    );

    daemon.shutdown();
}
