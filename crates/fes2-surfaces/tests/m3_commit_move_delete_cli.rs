use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

fn run_fes(kb_dir: &Path, cache_dir: &Path, args: &[&str]) -> Result<Output, String> {
    Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_ACTOR")
        .env_remove("FES2_AUTHOR")
        .arg("-C")
        .arg(kb_dir)
        .args(args)
        .output()
        .map_err(|e| format!("spawn fes: {e}"))
}

fn run_fes_json(kb_dir: &Path, cache_dir: &Path, args: &[&str]) -> Result<Value, String> {
    let out = run_fes(kb_dir, cache_dir, args)?;
    if !out.status.success() {
        return Err(format!(
            "fes {args:?} failed ({:?}): stdout={} stderr={}",
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("json parse: {e}"))
}

fn run_git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| format!("git spawn: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn setup_git_kb() -> Result<(TempDir, PathBuf, PathBuf, PathBuf), String> {
    let tmp = TempDir::new().map_err(|e| e.to_string())?;
    let repo = tmp.path().join("repo");
    let kb_dir = repo.join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).map_err(|e| e.to_string())?;
    let kb_str = kb_dir.to_string_lossy().into_owned();
    let _ = run_fes_json(
        &repo,
        &cache_dir,
        &["init", &kb_str, "--name", "proj", "--template", "notes"],
    )?;
    run_git(&repo, &["init"])?;
    run_git(&repo, &["config", "user.name", "FeS2 CLI Test"])?;
    run_git(&repo, &["config", "user.email", "cli@fes2.local"])?;
    run_git(&repo, &["add", "kb/kb.yaml", "kb/.gitignore"])?;
    run_git(&repo, &["commit", "-m", "initial"])?;
    Ok((tmp, repo, kb_dir, cache_dir))
}

#[test]
fn cli_delete_move_and_commit_across_separate_processes() {
    let (_tmp, repo, kb_dir, cache_dir) = setup_git_kb().unwrap();

    for (id, title) in [
        ("n-del-keep", "Delete Keep"),
        ("n-del-purge", "Delete Purge"),
        ("n-move", "Move Me"),
    ] {
        run_fes_json(
            &kb_dir,
            &cache_dir,
            &[
                "create", "-t", "note", "--id", id, "--title", title, "--body", "Body.",
            ],
        )
        .unwrap();
        run_fes_json(
            &kb_dir,
            &cache_dir,
            &["meta", "log", id, "--note", "Created audit line"],
        )
        .unwrap();
    }
    run_git(&repo, &["add", "."]).unwrap();
    run_git(&repo, &["commit", "-m", "add entries"]).unwrap();

    std::fs::write(repo.join("staged.txt"), "keep me\n").unwrap();
    run_git(&repo, &["add", "staged.txt"]).unwrap();

    // 1. Default `fes delete` keeps `.kb/meta/` with tombstone + `fes commit` succeeds
    run_fes_json(&kb_dir, &cache_dir, &["delete", "n-del-keep", "--force"]).unwrap();
    assert!(!kb_dir.join("notes/n-del-keep.md").exists());
    assert!(kb_dir.join(".kb/meta/n-del-keep.jsonl").exists());
    let c1 = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["commit", "n-del-keep", "-m", "Delete n-del-keep"],
    )
    .unwrap();
    assert!(c1["commit_sha"].as_str().is_some());

    // 2. `fes delete --purge-meta` removes `.kb/meta/` + `fes commit` stages both deletions
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &["delete", "n-del-purge", "--purge-meta", "--force"],
    )
    .unwrap();
    assert!(!kb_dir.join("notes/n-del-purge.md").exists());
    assert!(!kb_dir.join(".kb/meta/n-del-purge.jsonl").exists());
    let c2 = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["commit", "n-del-purge", "-m", "Purge n-del-purge"],
    )
    .unwrap();
    assert!(c2["commit_sha"].as_str().is_some());

    // 3. `fes move` followed by fresh CLI `fes commit` removes old path and adds new path
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &["move", "n-move", "archive/n-move.md", "--force"],
    )
    .unwrap();
    let c3 = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["commit", "n-move", "-m", "Move n-move"],
    )
    .unwrap();
    assert!(c3["commit_sha"].as_str().is_some());

    let head_tree = run_git(&repo, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
    assert!(!head_tree.contains("kb/notes/n-del-keep.md"));
    assert!(head_tree.contains("kb/.kb/meta/n-del-keep.jsonl"));
    assert!(!head_tree.contains("kb/notes/n-del-purge.md"));
    assert!(!head_tree.contains("kb/.kb/meta/n-del-purge.jsonl"));
    assert!(!head_tree.contains("kb/notes/n-move.md"));
    assert!(head_tree.contains("kb/archive/n-move.md"));

    let status = run_git(&repo, &["status", "--porcelain"]).unwrap();
    assert_eq!(status, "A  staged.txt");
}

#[test]
fn mcp_preserves_15_tools_and_supports_kb_delete_purge_meta() {
    let (_tmp, _repo, kb_dir, cache_dir) = setup_git_kb().unwrap();

    let keep_created = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "--id",
            "mcp-keep",
            "--title",
            "Keep Meta",
            "--body",
            "Body.",
        ],
    )
    .unwrap();
    let keep_hash = keep_created["content_hash"].as_str().unwrap().to_owned();
    let purge_created = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "--id",
            "mcp-purge",
            "--title",
            "Purge Meta",
            "--body",
            "Body.",
        ],
    )
    .unwrap();
    let purge_hash = purge_created["content_hash"].as_str().unwrap().to_owned();

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", &cache_dir)
        .arg("-C")
        .arg(&kb_dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let mut sin = child.stdin.take().unwrap();
        let reqs = [
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"kb_meta_append","arguments":{"id":"mcp-purge","kind":"work_log","note":"Will purge"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"kb_delete","arguments":{"id":"mcp-keep","expect_hash":keep_hash}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"kb_delete","arguments":{"id":"mcp-purge","expect_hash":purge_hash,"purge_meta":true}}}),
        ];
        for r in reqs {
            writeln!(sin, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4);

    let tools = lines[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 15, "ADR-0003 requires strictly 15 MCP tools");
    let del_tool = tools.iter().find(|t| t["name"] == "kb_delete").unwrap();
    assert!(del_tool["inputSchema"]["properties"]
        .get("purge_meta")
        .is_some());

    assert_eq!(lines[2]["result"]["isError"], false);
    assert_eq!(lines[3]["result"]["isError"], false);
    assert!(!kb_dir.join("notes/mcp-keep.md").exists());
    assert!(kb_dir.join(".kb/meta/mcp-keep.jsonl").exists());
    assert!(!kb_dir.join("notes/mcp-purge.md").exists());
    assert!(!kb_dir.join(".kb/meta/mcp-purge.jsonl").exists());
}
