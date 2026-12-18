// Every test here exercises Unix file permissions.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::TempDir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[cfg(unix)]
struct ChmodRestoreGuard {
    paths: Vec<(PathBuf, u32)>,
}

#[cfg(unix)]
impl ChmodRestoreGuard {
    fn new() -> Self {
        Self { paths: Vec::new() }
    }

    fn lock_dir(&mut self, path: &Path) {
        self.paths.push((path.to_path_buf(), 0o755));
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
}

#[cfg(unix)]
impl Drop for ChmodRestoreGuard {
    fn drop(&mut self) {
        for (path, mode) in self.paths.iter().rev() {
            if path.exists() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode));
            }
        }
    }
}

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_CACHE_DIR", cache_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn seed_tri_library(root: &Path, cache_dir: &Path) {
    for kb in ["alpha", "beta", "gamma"] {
        let dir = root.join(kb);
        let (code, _, err) = run_fes(
            root,
            cache_dir,
            &[
                "init",
                dir.to_str().unwrap(),
                "--name",
                kb,
                "--template",
                "notes",
            ],
        );
        assert_eq!(code, 0, "init {kb} failed: {err}");
    }
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"tri\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\ngamma = \"gamma\"\n",
    )
    .unwrap();
    for (kb, id, title) in [
        ("alpha", "a-1", "Alpha One"),
        ("beta", "b-1", "Beta Cached One"),
        ("beta", "b-2", "Beta Cached Two"),
        ("gamma", "g-1", "Gamma One"),
    ] {
        let (code, _, err) = run_fes(
            root,
            cache_dir,
            &[
                "create",
                "-k",
                kb,
                "--type",
                "note",
                "--id",
                id,
                "--title",
                title,
                "--tag",
                "stage3",
                "--body",
                "Entry body text.\n",
            ],
        );
        assert_eq!(code, 0, "create {kb}:{id} failed: {err}");
    }
    let (scode, _, serr) = run_fes(root, cache_dir, &["sync"]);
    assert_eq!(scode, 0, "sync failed: {serr}");
}

#[cfg(unix)]
#[test]
fn cli_stage3_scoping_error_codes_and_from_index_indicators() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    seed_tri_library(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    std::fs::remove_dir_all(root.join("gamma")).unwrap();

    // 1. `orient beta:b-1` without --from-index returns PERMISSION_DENIED JSON.
    let (o_code, _, o_err) = run_fes(
        &root,
        &cache_dir,
        &["--format", "json", "orient", "beta:b-1"],
    );
    assert_eq!(o_code, 1);
    let o_json: Value = serde_json::from_str(&o_err).unwrap();
    assert_eq!(o_json["error"]["code"], "PERMISSION_DENIED");

    // 2. `-k alpha` scoping across query, orient, and lint has zero warnings and empty unreadable_kbs.
    for cmd in ["query", "orient", "lint"] {
        let (j_code, j_out, j_err) =
            run_fes(&root, &cache_dir, &["--format", "json", cmd, "-k", "alpha"]);
        assert_eq!(j_code, 0, "{cmd} -k alpha json failed: {j_err}");
        assert!(j_err.trim().is_empty(), "{cmd} stderr not empty: {j_err}");
        let j_val: Value = serde_json::from_str(&j_out).unwrap();
        assert!(
            j_val.get("unreadable_kbs").is_none() || j_val["unreadable_kbs"] == json!([]),
            "{cmd} -k alpha unexpected unreadable_kbs: {j_val}"
        );

        let (t_code, _, t_err) =
            run_fes(&root, &cache_dir, &["--format", "text", cmd, "-k", "alpha"]);
        assert_eq!(t_code, 0, "{cmd} -k alpha text failed: {t_err}");
        assert!(
            t_err.trim().is_empty(),
            "{cmd} -k alpha text stderr not empty: {t_err}"
        );
    }

    // 3. `tags --format text` shows unreadable=[...] and SCREAMING_SNAKE_CASE codes on stderr.
    let (tg_code, tg_out, tg_err) = run_fes(&root, &cache_dir, &["--format", "text", "tags"]);
    assert_eq!(tg_code, 0, "tags failed: {tg_err}");
    assert!(
        tg_out.contains("unreadable=[beta, gamma]"),
        "stdout:\n{tg_out}"
    );
    assert!(
        tg_err.contains("beta (PERMISSION_DENIED)"),
        "stderr:\n{tg_err}"
    );
    assert!(tg_err.contains("gamma (KB_NOT_FOUND)"), "stderr:\n{tg_err}");

    // 4. `orient --from-index beta:b-1 --format text` marks focal entry with [from_index].
    let (oi_code, oi_out, _) = run_fes(
        &root,
        &cache_dir,
        &["--format", "text", "orient", "--from-index", "beta:b-1"],
    );
    assert_eq!(oi_code, 0);
    assert!(
        oi_out.contains("=== Focal Entry: beta:b-1 [unverified] (notes/b-1.md) [from_index] ==="),
        "orient focal header:\n{oi_out}"
    );
}

#[cfg(unix)]
#[test]
fn http_api_v2_and_mcp_batch_from_index_parity() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    seed_tri_library(&root, &cache_dir);

    let daemon = start_daemon(DaemonConfig {
        cwd: root.clone(),
        cache_dir: Some(cache_dir.clone()),
        bind: "127.0.0.1:0".to_owned(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .unwrap();
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();
    let mut stream = daemon.open_http_pair_stream().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let req_raw = format!(
        "GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req_raw.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let (_, body) = buf.split_once("\r\n\r\n").unwrap();
    let disc: Value = serde_json::from_str(body).unwrap();
    assert_eq!(disc["rpc_ops"]["orient"]["params"]["from_index"], false);
    assert_eq!(disc["rpc_ops"]["get"]["params"]["from_index"], false);
    daemon.shutdown();

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(&root)
        .arg("mcp")
        .env("FES2_CACHE_DIR", &cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "kb_get",
                "arguments": { "ids": ["alpha:a-1", "beta:b-1"], "from_index": true }
            }
        });
        writeln!(sin, "{req}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let resp: Value = serde_json::from_str(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
    let summary = resp["result"]["content"][0]["text"].as_str().unwrap();
    assert!(summary.contains("[from_index]"), "MCP summary:\n{summary}");
}
