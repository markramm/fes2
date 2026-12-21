// Every test here exercises Unix file permissions.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

fn init_three_kb_library(root: &Path, cache_dir: &Path) {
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

    assert_eq!(
        run_fes(
            root,
            cache_dir,
            &[
                "create",
                "-k",
                "alpha",
                "-t",
                "note",
                "--id",
                "a-1",
                "--title",
                "Alpha Item",
                "--body",
                "Readable body.",
            ],
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            root,
            cache_dir,
            &[
                "create",
                "-k",
                "beta",
                "-t",
                "note",
                "--id",
                "b-1",
                "--title",
                "Beta Cached Item",
                "--body",
                "Cached body line 1.\nCached body line 2.",
            ],
        )
        .0,
        0
    );
    assert_eq!(run_fes(root, cache_dir, &["health"]).0, 0);
}

#[cfg(unix)]
#[test]
fn cli_unreadable_kbs_emit_structured_json_and_single_rolled_up_stderr_warning() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    init_three_kb_library(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    guard.lock_dir(&root.join("gamma"));

    for cmd in ["health", "orient", "query", "lint"] {
        // JSON mode: structured unreadable_kbs, zero stderr noise
        let (j_code, j_out, j_err) = run_fes(&root, &cache_dir, &["--format", "json", cmd]);
        assert_eq!(j_code, 0, "{cmd} json stderr: {j_err}");
        assert!(
            j_err.trim().is_empty(),
            "{cmd} json stderr not empty: {j_err}"
        );
        let val: Value = serde_json::from_str(&j_out).unwrap();
        let unrd = val["unreadable_kbs"].as_array().unwrap();
        assert_eq!(unrd.len(), 2, "{cmd} unreadable_kbs: {val}");
        assert_eq!(unrd[0]["kb"], "beta");
        assert_eq!(unrd[1]["kb"], "gamma");

        // Text mode: at most ONE rolled-up summary warning line on stderr
        let (t_code, t_out, t_err) = run_fes(&root, &cache_dir, &["--format", "text", cmd]);
        assert_eq!(t_code, 0, "{cmd} text stderr: {t_err}");
        let err_lines: Vec<&str> = t_err.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(
            err_lines.len(),
            1,
            "{cmd} expected exactly 1 rolled-up stderr warning line, got:\n{t_err}"
        );
        assert!(err_lines[0].contains("2 unreadable KB(s)"));
        assert!(err_lines[0].contains("beta"));
        assert!(err_lines[0].contains("gamma"));
        assert!(!t_out.is_empty());
    }
}

#[cfg(unix)]
#[test]
fn cli_and_mcp_from_index_fallback_and_health_cache_path_parity() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    init_three_kb_library(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));

    // CLI `fes get beta:b-1 --from-index` (JSON & text)
    let (g_code, g_out, _) = run_fes(
        &root,
        &cache_dir,
        &["--format", "json", "get", "beta:b-1", "--from-index"],
    );
    assert_eq!(g_code, 0);
    let g_val: Value = serde_json::from_str(&g_out).unwrap();
    assert_eq!(g_val["from_index"], true);
    assert_eq!(g_val["title"], "Beta Cached Item");
    assert!(g_val["body"]
        .as_str()
        .unwrap()
        .contains("Cached body line 1."));

    let (gt_code, gt_out, _) = run_fes(
        &root,
        &cache_dir,
        &["--format", "text", "get", "beta:b-1", "--from-index"],
    );
    assert_eq!(gt_code, 0);
    assert!(gt_out.contains("[from_index]"));

    // CLI `fes orient beta:b-1 --from-index`
    let (o_code, o_out, _) = run_fes(
        &root,
        &cache_dir,
        &["--format", "json", "orient", "beta:b-1", "--from-index"],
    );
    assert_eq!(o_code, 0);
    let o_val: Value = serde_json::from_str(&o_out).unwrap();
    assert_eq!(o_val["from_index"], true);
    assert_eq!(o_val["focal_entry"]["from_index"], true);
    assert_eq!(o_val["focal_entry"]["id"], "b-1");

    // MCP static 15 tools + kb_get/kb_orient with from_index: true
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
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
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_get","arguments":{"id":"beta:b-1","from_index":true}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_orient","arguments":{"id":"beta:b-1","from_index":true}}}),
        ];
        for r in reqs {
            writeln!(sin, "{r}").unwrap();
        }
    }
    let mcp_out = child.wait_with_output().unwrap();
    assert_eq!(mcp_out.status.code(), Some(0));
    let resps: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 3);
    assert_eq!(resps[0]["result"]["tools"].as_array().unwrap().len(), 15);
    assert_eq!(resps[1]["result"]["isError"], false);
    assert_eq!(resps[1]["result"]["structuredContent"]["from_index"], true);
    assert_eq!(resps[2]["result"]["isError"], false);
    assert_eq!(resps[2]["result"]["structuredContent"]["from_index"], true);

    // Default cache path parity with docs/shadow-trial.md (~/.cache/fes2/ when XDG_CACHE_HOME/FES2_CACHE_DIR unset)
    let fake_home = tmp.path().join("fake-home");
    std::fs::create_dir_all(&fake_home).unwrap();
    let home_health = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(&root)
        .args(["--format", "json", "health"])
        .env("HOME", &fake_home)
        .env_remove("FES2_DENY_DEFAULT_CACHE")
        .env_remove("FES2_CACHE_DIR")
        .env_remove("XDG_CACHE_HOME")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(home_health.status.code(), Some(0));
    let hh_val: Value = serde_json::from_slice(&home_health.stdout).unwrap();
    let expected_prefix = fake_home.join(".cache").join("fes2");
    assert!(
        Path::new(hh_val["cache_db_path"].as_str().unwrap()).starts_with(&expected_prefix),
        "expected cache_db_path under {}, got {}",
        expected_prefix.display(),
        hh_val["cache_db_path"]
    );
}

#[cfg(unix)]
fn seed_b2_and_meta_log(root: &Path, cache_dir: &Path) {
    assert_eq!(
        run_fes(
            root,
            cache_dir,
            &[
                "create",
                "-k",
                "beta",
                "-t",
                "note",
                "--id",
                "b-2",
                "--title",
                "Beta Second",
                "--body",
                "Second cached body.",
            ],
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            root,
            cache_dir,
            &[
                "meta",
                "log",
                "beta:b-1",
                "--kind",
                "work-log",
                "--note",
                "SECRET-META-NOTE",
            ],
        )
        .0,
        0
    );
    assert_eq!(run_fes(root, cache_dir, &["health"]).0, 0);
}

#[cfg(unix)]
#[test]
fn cli_from_index_batch_and_missing_entry_errors() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    let cold_cache_dir = tmp.path().join("cold-cache");
    std::fs::create_dir_all(&root).unwrap();
    init_three_kb_library(&root, &cache_dir);
    seed_b2_and_meta_log(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    guard.lock_dir(&root.join("gamma"));

    let (batch_code, batch_out, batch_err) = run_fes(
        &root,
        &cache_dir,
        &[
            "--format",
            "json",
            "get",
            "alpha:a-1",
            "beta:b-1",
            "--from-index",
        ],
    );
    assert_eq!(batch_code, 0, "batch get stderr: {batch_err}");
    let batch_val: Value = serde_json::from_str(&batch_out).unwrap();
    let arr = batch_val.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["from_index"], true);
    assert_eq!(arr[1]["from_index"], true);

    for (cdir, args) in [
        (
            &cache_dir,
            vec![
                "--format",
                "json",
                "get",
                "beta:does-not-exist",
                "--from-index",
            ],
        ),
        (
            &cache_dir,
            vec![
                "--format",
                "json",
                "get",
                "alpha:a-1",
                "beta:does-not-exist",
                "--from-index",
            ],
        ),
        (
            &cold_cache_dir,
            vec!["--format", "json", "get", "beta:b-1", "--from-index"],
        ),
    ] {
        let (code, _, err) = run_fes(&root, cdir, &args);
        assert_eq!(code, 1);
        let err_json: Value = serde_json::from_str(&err).unwrap();
        assert_eq!(err_json["error"]["code"], "NOT_FOUND");
    }
}

#[cfg(unix)]
#[test]
fn cli_and_mcp_from_index_cold_copy_and_batch_roundtrip() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    init_three_kb_library(&root, &cache_dir);
    seed_b2_and_meta_log(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("beta"));
    guard.lock_dir(&root.join("gamma"));

    let (cc_code, cc_out, _) = run_fes(
        &root,
        &cache_dir,
        &[
            "--format",
            "json",
            "orient",
            "beta:b-1",
            "--from-index",
            "--cold-copy",
        ],
    );
    assert_eq!(cc_code, 0);
    let cc_val: Value = serde_json::from_str(&cc_out).unwrap();
    assert_eq!(cc_val["from_index"], true);
    assert_eq!(cc_val["cold_copy"], true);
    assert!(
        cc_val["sections"].is_null() || cc_val["sections"].as_object().is_none_or(|m| m.is_empty())
    );
    assert!(
        cc_val["focal_entry"]["fields"].is_null()
            || cc_val["focal_entry"]["fields"]
                .as_object()
                .is_none_or(|m| m.is_empty())
    );
    assert!(
        cc_val["focal_entry"]["meta_tail"].is_null()
            || cc_val["focal_entry"]["meta_tail"]
                .as_array()
                .is_none_or(|a| a.is_empty())
    );
    assert_eq!(cc_val["focal_entry"]["epistemic"]["state"], "unverified");

    let (cct_code, cct_out, _) = run_fes(
        &root,
        &cache_dir,
        &[
            "--format",
            "text",
            "orient",
            "beta:b-1",
            "--from-index",
            "--cold-copy",
        ],
    );
    assert_eq!(cct_code, 0);
    assert!(cct_out.contains("Cached body line 1."));
    assert!(!cct_out.contains("SECRET-META-NOTE"));
    assert!(!cct_out.contains("beta:b-1"));
    assert!(!cct_out.contains("Focal Entry"));
    assert!(!cct_out.contains("source: index"));
    assert!(!cct_out.contains("unverified"));

    run_mcp_from_index_checks(&root, &cache_dir);
}

#[cfg(unix)]
fn run_mcp_from_index_checks(root: &Path, cache_dir: &Path) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_fes2"))
        .arg("-C")
        .arg(root)
        .arg("mcp")
        .env("FES2_CACHE_DIR", cache_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut sin = child.stdin.take().unwrap();
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"kb_get","arguments":{"ids":["alpha:a-1","beta:b-2"],"from_index":true}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_get","arguments":{"id":"beta:missing-id","from_index":true}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_orient","arguments":{"id":"beta:b-1","from_index":true,"cold_copy":true}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kb_orient","arguments":{"from_index":true}}}),
        ];
        for r in reqs {
            writeln!(sin, "{r}").unwrap();
        }
    }
    let mcp_out = child.wait_with_output().unwrap();
    assert_eq!(mcp_out.status.code(), Some(0));
    let resps: Vec<Value> = String::from_utf8_lossy(&mcp_out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(resps.len(), 4);
    assert_eq!(resps[0]["result"]["isError"], false);
    let mcp_batch = resps[0]["result"]["structuredContent"]["entries"]
        .as_array()
        .unwrap();
    assert_eq!(mcp_batch.len(), 2);
    assert_eq!(mcp_batch[0]["from_index"], true);
    assert_eq!(mcp_batch[1]["from_index"], true);
    assert_eq!(resps[1]["result"]["isError"], true);
    assert!(resps[1]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("NOT_FOUND"));
    assert_eq!(resps[2]["result"]["isError"], false);
    assert_eq!(resps[2]["result"]["structuredContent"]["from_index"], true);
    assert_eq!(resps[2]["result"]["structuredContent"]["cold_copy"], true);
    let cold_txt = resps[2]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(cold_txt.contains("Cached body line 1."));
    assert!(!cold_txt.contains("SECRET-META-NOTE"));
    assert!(!cold_txt.contains("beta:b-1"));
    assert!(!cold_txt.contains("unverified"));
    assert!(!cold_txt.contains("[from_index]"));
    assert_eq!(resps[3]["result"]["isError"], false);
    assert_eq!(resps[3]["result"]["structuredContent"]["from_index"], true);
    assert_eq!(
        resps[3]["result"]["structuredContent"]["unreadable_kbs"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[cfg(unix)]
#[test]
fn cli_all_kbs_unreadable_behavior() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("ws");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&root).unwrap();
    init_three_kb_library(&root, &cache_dir);

    let mut guard = ChmodRestoreGuard::new();
    guard.lock_dir(&root.join("alpha"));
    guard.lock_dir(&root.join("beta"));
    guard.lock_dir(&root.join("gamma"));

    for cmd in ["health", "orient", "query", "lint"] {
        let (code, out, err) = run_fes(&root, &cache_dir, &["--format", "json", cmd]);
        assert_eq!(code, 0, "{cmd} failed: {err}");
        assert!(err.trim().is_empty(), "{cmd} json stderr not empty: {err}");
        let val: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(val["unreadable_kbs"].as_array().unwrap().len(), 3);
    }

    let (t_code, _, t_err) = run_fes(&root, &cache_dir, &["--format", "text", "health"]);
    assert_eq!(t_code, 0);
    let err_lines: Vec<&str> = t_err.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(err_lines.len(), 1);
    assert!(err_lines[0].contains("3 unreadable KB(s)"));

    let (oi_code, oi_out, _) = run_fes(
        &root,
        &cache_dir,
        &["--format", "json", "orient", "--from-index"],
    );
    assert_eq!(oi_code, 0);
    let oi_val: Value = serde_json::from_str(&oi_out).unwrap();
    assert_eq!(oi_val["from_index"], true);
    assert_eq!(oi_val["unreadable_kbs"].as_array().unwrap().len(), 3);
    assert!(oi_val["kbs"].as_array().unwrap().len() >= 2);
}
