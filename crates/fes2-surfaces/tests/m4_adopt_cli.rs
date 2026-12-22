#![allow(clippy::unwrap_used)]

use crate::common::isolated_command;
use serde_json::Value;
use std::fs;
use tempfile::TempDir;

fn run_fes(cwd: &std::path::Path, cache_dir: &std::path::Path, args: &[&str]) -> (i32, String, String) {
    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .current_dir(cwd)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .env("FES2_NO_DAEMON", "1")
        .env("FES2_CACHE_DIR", cache_dir)
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn adopt_write_preserves_mixed_case_type_skips_readme_and_lints_clean() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    let readme = "# My Vault\n\nOverview.\n";
    let decision = "---\ntitle: Keep Type Case\ntype: Decision\npriority: 1\n---\nBody.\n";
    let plain = "# Scratch\n\nPlain markdown note.\n";
    fs::write(root.join("README.md"), readme).unwrap();
    fs::write(root.join("decision.md"), decision).unwrap();
    fs::write(root.join("scratch.md"), plain).unwrap();

    let (code, stdout, stderr) = run_fes(&root, &cache_dir, &["adopt", "--write", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["md_files"], 2, "README.md must be skipped: {report}");
    assert_eq!(report["wrote_kb_yaml"], true);
    assert!(
        report["types"].get("Decision").is_some(),
        "mixed-case type 'Decision' must be preserved as written: {report}"
    );
    assert!(report["types"].get("decision").is_none());

    assert_eq!(fs::read_to_string(root.join("README.md")).unwrap(), readme);
    assert_eq!(
        fs::read_to_string(root.join("decision.md")).unwrap(),
        decision
    );
    assert_eq!(fs::read_to_string(root.join("scratch.md")).unwrap(), plain);

    let (lint_code, lint_stdout, lint_stderr) =
        run_fes(&root, &cache_dir, &["lint", "--format", "json"]);
    assert_eq!(
        lint_code, 0,
        "fes lint failed after adopt --write:\nstdout={lint_stdout}\nstderr={lint_stderr}"
    );
    let lint: Value = serde_json::from_str(&lint_stdout).unwrap();
    assert_eq!(lint["error_count"], 0, "lint report: {lint}");
}
