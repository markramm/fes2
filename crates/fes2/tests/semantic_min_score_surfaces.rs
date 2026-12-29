#![allow(clippy::unwrap_used)]

use crate::common::isolated_command;
use serde_json::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, String, String) {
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
fn cli_min_score_refuses_out_of_range_and_reports_lexical_drop() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("kb.yaml"),
        "version: 2\nname: notes\nsearch:\n  semantic:\n    min_score: 0.25\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();
    fs::write(
        root.join("n1.md"),
        "---\ntitle: Hello\ntype: note\n---\nSome content.\n",
    )
    .unwrap();

    // Out-of-range positive & negative cutoffs fail with INVALID_ARGUMENT.
    for bad in ["1.5", "-1.1"] {
        let (code, _out, err) = run_fes(
            &root,
            &cache_dir,
            &["query", "hello", "--min-score", bad, "--json"],
        );
        assert_ne!(code, 0, "expected failure for --min-score {bad}");
        assert!(err.contains("INVALID_ARGUMENT"), "stderr: {err}");
    }

    // Lexical query with --min-score notes that min_score was ignored in lexical mode.
    let (code, out, err) = run_fes(
        &root,
        &cache_dir,
        &["query", "hello", "--min-score", "0.2", "--json"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    let v: Value = serde_json::from_str(&out).unwrap();
    let dropped = v["filters_dropped"].as_array().unwrap();
    assert!(
        dropped
            .iter()
            .any(|d| d.as_str().unwrap_or("").contains("min_score")),
        "expected min_score drop note: {v}"
    );
}
