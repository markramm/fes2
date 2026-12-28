#![allow(clippy::unwrap_used)]

use crate::common::isolated_command;
use serde_json::Value;
use std::fs;
use tempfile::TempDir;

fn run_fes(
    cwd: &std::path::Path,
    cache_dir: &std::path::Path,
    args: &[&str],
) -> (i32, String, String) {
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

#[test]
fn adopt_dry_run_obsidian_vault_is_non_destructive_and_valid_v2() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(root.join(".obsidian")).unwrap();
    fs::write(root.join(".obsidian/app.json"), "{}").unwrap();
    fs::create_dir_all(root.join(".trash")).unwrap();
    fs::write(root.join(".trash/old.md"), "deleted").unwrap();

    let decision_md =
        "---\ntitle: Use Rust\ntype: decision\npriority: 2\nreviewed: true\n---\nFast.\n";
    let empty_fm_md = "---\n---\nBody with horizontal rule.\n---\nMore text.\n";
    let plain_md = "# Scratch Note\n\nPlain markdown body.\n";
    fs::write(root.join("decision.md"), decision_md).unwrap();
    fs::write(root.join("empty-fm.md"), empty_fm_md).unwrap();
    fs::write(root.join("scratch.md"), plain_md).unwrap();

    let (code, stdout, stderr) = run_fes(
        &root,
        &cache_dir,
        &["adopt", "--dry-run", "--name", "my-vault", "--json"],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let v: Value = serde_json::from_str(&stdout).unwrap();

    assert_eq!(v["vault_kind"], "obsidian");
    assert_eq!(v["kb_name"], "my-vault");
    assert_eq!(v["md_files"], 3);
    assert_eq!(v["files_with_frontmatter"], 1);
    assert_eq!(v["plain_md_files"], 2);
    assert_eq!(v["wrote_kb_yaml"], false);
    assert_eq!(v["modified_md_files"], 0);

    let globs: Vec<&str> = v["ignore_globs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(globs.contains(&".obsidian/**"));
    assert!(globs.contains(&".trash/**"));

    let proposed = v["proposed_kb_yaml"].as_str().unwrap();
    assert!(proposed.contains("version: 2"));
    assert!(v["types"].get("decision").is_some());
    assert!(v["types"].get("note").is_some());

    assert!(!root.join("kb.yaml").exists());
    assert_eq!(
        fs::read_to_string(root.join("decision.md")).unwrap(),
        decision_md
    );
    assert_eq!(
        fs::read_to_string(root.join("scratch.md")).unwrap(),
        plain_md
    );
}

#[test]
fn adopt_write_refuses_to_overwrite_existing_kb_yaml() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    let note = "# Hello\n\nBody stays untouched.\n";
    fs::write(root.join("hello.md"), note).unwrap();

    let (code, stdout, stderr) = run_fes(&root, &cache_dir, &["adopt", "--write", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let v: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(v["vault_kind"], "plain-markdown");
    assert_eq!(v["wrote_kb_yaml"], true);
    assert_eq!(fs::read_to_string(root.join("hello.md")).unwrap(), note);

    let (second_code, _second_stdout, second_stderr) =
        run_fes(&root, &cache_dir, &["adopt", "--write", "--json"]);
    assert_ne!(second_code, 0);
    assert!(
        second_stderr.contains("CONFLICT") || second_stderr.contains("refusing to overwrite"),
        "stderr: {second_stderr}"
    );
}

fn warnings(report: &Value) -> String {
    let list = report["warnings"].as_array().unwrap();
    list.iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn adopt_names_the_notes_that_lint_will_reject() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("ok.md"), "# Fine\n").unwrap();
    fs::write(root.join("broken.md"), "---\ntitle: a: b: c\n---\nx\n").unwrap();
    fs::write(root.join("year.md"), "---\ntitle: y\ntype: 2024\n---\nx\n").unwrap();
    fs::write(root.join("latin.md"), b"caf\xe9\n").unwrap();

    let (code, stdout, stderr) = run_fes(&root, &cache_dir, &["adopt", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["md_files"], 4);
    assert_eq!(report["files_with_frontmatter"], 2);
    assert_eq!(report["plain_md_files"], 1);
    let warnings = warnings(&report);
    for file in ["broken.md", "year.md", "latin.md"] {
        assert!(warnings.contains(file), "{file} not in: {warnings}");
    }
    assert!(!warnings.contains("ok.md"), "{warnings}");
}

#[test]
fn adopt_warns_when_an_ignored_folder_holds_notes() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    for dir in ["Projects/Build/deep", "target", "node_modules/pkg"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join("Projects/Build/deep/house.md"), "# House\n").unwrap();
    fs::write(root.join("target/out.txt"), "x").unwrap();
    fs::write(root.join("node_modules/pkg/notes.md"), "# Pkg\n").unwrap();

    let (code, stdout, stderr) = run_fes(&root, &cache_dir, &["adopt", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    let warnings = warnings(&report);
    assert!(
        warnings.contains("`Projects/Build/` holds 1 note(s)"),
        "{warnings}"
    );
    assert!(!warnings.contains("target"), "{warnings}");
    assert!(!warnings.contains("node_modules"), "{warnings}");
}

#[test]
fn adopt_accepts_glob_characters_in_folder_names() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    let cache_dir = tmp.path().join("cache");
    for dir in ["{x}/templates", "[]/templates", "a[b/templates"] {
        fs::create_dir_all(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("t.md"), "---\ntype: Nope\n---\n").unwrap();
    }
    fs::write(root.join("n.md"), "# N\n").unwrap();

    let (code, _stdout, stderr) = run_fes(&root, &cache_dir, &["adopt", "--write", "--json"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let (code, stdout, _) = run_fes(&root, &cache_dir, &["lint", "--format", "json"]);
    assert_eq!(code, 0, "the templates must stay ignored: {stdout}");
}

#[test]
fn adopt_jsonl_is_one_line() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("vault");
    fs::create_dir_all(&root).unwrap();
    let cache_dir = tmp.path().join("cache");
    let (code, stdout, _) = run_fes(&root, &cache_dir, &["adopt", "--jsonl"]);
    assert_eq!(code, 0);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str::<Value>(&stdout).unwrap();
}
