//! `--json` callers must be able to parse both streams, and `--summary` must actually be small.
#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

struct Ws {
    _tmp: TempDir,
    kb: PathBuf,
    cache: PathBuf,
}

fn seed_kb_with_broken_links() -> Ws {
    let tmp = TempDir::new().unwrap();
    let kb = tmp.path().join("notes");
    let cache = tmp.path().join("cache");
    std::fs::create_dir_all(&kb).unwrap();
    let ws = Ws {
        _tmp: tmp,
        kb,
        cache,
    };
    let (code, _, err) = run_fes(&ws, &["init", ".", "--template", "notes"]);
    assert_eq!(code, 0, "init stderr: {err}");
    write_note(&ws.kb, "a", "See [[gone-1]] and [[gone-2]].");
    write_note(&ws.kb, "b", "Plain.");
    ws
}

fn write_note(kb: &Path, id: &str, body: &str) {
    std::fs::write(
        kb.join(format!("{id}.md")),
        format!("---\nid: {id}\ntitle: Note {id}\ntype: note\n---\n\n{body}\n"),
    )
    .unwrap();
}

fn run_fes(ws: &Ws, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(&ws.kb)
        .args(args)
        .env("FES2_CACHE_DIR", &ws.cache)
        .env("FES2_NO_DAEMON", "1")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn batch_get_json_reports_every_skipped_id_as_one_parseable_document() {
    let ws = seed_kb_with_broken_links();
    for format in ["json", "jsonl"] {
        let (code, out, err) = run_fes(
            &ws,
            &["--format", format, "get", "nope-1", "a", "nope-2", "b"],
        );
        assert_eq!(code, 1, "stderr: {err}");
        let err_doc: Value = serde_json::from_str(&err).unwrap();
        assert_eq!(err_doc["error"]["code"], "NOT_FOUND");
        let skipped = err_doc["skipped"].as_array().unwrap();
        let ids: Vec<_> = skipped.iter().map(|s| s["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["nope-1", "nope-2"]);
        assert!(skipped.iter().all(|s| s["error"]["code"] == "NOT_FOUND"));
        assert!(out.contains("Note a") && out.contains("Note b"), "{out}");
    }
}

#[test]
fn batch_get_json_with_nothing_resolved_emits_one_error_document() {
    let ws = seed_kb_with_broken_links();
    let (code, out, err) = run_fes(&ws, &["--json", "get", "nope-1", "nope-2"]);
    assert_eq!(code, 1);
    assert!(out.is_empty(), "{out}");
    let err_doc: Value = serde_json::from_str(&err).unwrap();
    assert_eq!(err_doc["error"]["code"], "NOT_FOUND");
    assert_eq!(err_doc["skipped"].as_array().unwrap().len(), 2);
}

#[test]
fn batch_get_text_keeps_one_warning_line_per_skipped_id() {
    let ws = seed_kb_with_broken_links();
    let (code, _, err) = run_fes(&ws, &["--format", "text", "get", "nope-1", "a", "nope-2"]);
    assert_eq!(code, 1);
    let warnings: Vec<_> = err.lines().collect();
    assert_eq!(warnings.len(), 2, "{err}");
    assert!(warnings[0].starts_with("warning: skipped 'nope-1'"));
    assert!(warnings[1].starts_with("warning: skipped 'nope-2'"));
}

#[test]
fn lint_summary_json_omits_findings_and_says_so() {
    let ws = seed_kb_with_broken_links();
    let (full_code, full_out, _) = run_fes(&ws, &["lint", "--json"]);
    let full: Value = serde_json::from_str(&full_out).unwrap();
    assert_eq!(full_code, 5);
    assert_eq!(full["findings"].as_array().unwrap().len(), 2);

    let (code, out, _) = run_fes(&ws, &["lint", "--summary", "--json"]);
    assert_eq!(code, 5);
    let sum: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sum["findings"], Value::Array(Vec::new()));
    assert_eq!(sum["truncated"], true);
    assert_eq!(sum["error_count"], full["error_count"]);
    assert_eq!(sum["per_kb"], full["per_kb"]);
    assert_eq!(sum["broken_links"], full["broken_links"]);

    let (_, sampled, _) = run_fes(&ws, &["lint", "--summary", "--limit", "1", "--json"]);
    let sampled: Value = serde_json::from_str(&sampled).unwrap();
    assert_eq!(sampled["findings"].as_array().unwrap().len(), 1);

    let (_, lines, _) = run_fes(&ws, &["lint", "--summary", "--jsonl"]);
    assert_eq!(lines.lines().count(), 1, "{lines}");
    let row: Value = serde_json::from_str(&lines).unwrap();
    assert_eq!(row["error_count"], full["error_count"]);
}

#[test]
fn clean_lint_summary_is_not_marked_truncated() {
    let ws = seed_kb_with_broken_links();
    write_note(&ws.kb, "a", "No links now.");
    let (code, out, _) = run_fes(&ws, &["lint", "--summary", "--json"]);
    assert_eq!(code, 0);
    let sum: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(sum["error_count"], 0);
    assert!(sum.get("truncated").is_none(), "{sum}");
}
