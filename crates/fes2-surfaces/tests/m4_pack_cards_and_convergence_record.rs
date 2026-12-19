#![allow(clippy::expect_used, clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(cwd: &Path, cache_dir: &Path, args: &[&str]) -> (i32, Value, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cache_dir)
        .env("FES2_NO_DAEMON", "1")
        .env("FES2_FORMAT", "json")
        .args(["-C"])
        .arg(cwd)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn fes");
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let parsed = if !stdout.trim().is_empty() {
        serde_json::from_str(&stdout).unwrap_or(Value::Null)
    } else if !stderr.trim().is_empty() {
        serde_json::from_str(&stderr).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    (code, parsed, stderr)
}

fn write_seam_pack(pack_dir: &Path) {
    std::fs::create_dir_all(pack_dir.join("footguns")).unwrap();
    std::fs::create_dir_all(pack_dir.join("decisions")).unwrap();
    std::fs::write(
        pack_dir.join("kb.yaml"),
        r#"version: 2
name: rust-craft
description: "Rust footguns and decisions"
read_only: true
types:
  footgun:
    default_path: "footguns/{id}.md"
    fields:
      severity: { type: select, options: [critical, high, medium], required: true }
  decision_matrix:
    default_path: "decisions/{id}.md"
    fields: {}
"#,
    )
    .unwrap();
    std::fs::write(
        pack_dir.join("footguns/fg-sqlite-wal.md"),
        r#"---
id: fg-sqlite-wal
title: "SQLite WAL init hits SQLITE_BUSY under parallel startup"
type: footgun
severity: critical
tags: [rust, sqlite, wal]
---

# SQLite WAL init

## Idiomatic Fix

Check PRAGMA user_version read-only first and retry PRAGMA journal_mode = WAL with backoff before running DDL.
"#,
    )
    .unwrap();
    std::fs::write(
        pack_dir.join("footguns/fg-godot-physics.md"),
        r#"---
id: fg-godot-physics
title: "Godot CharacterBody3D jitter on non-physics frames"
type: footgun
severity: critical
tags: [godot, physics]
---

# Godot physics

## Idiomatic Fix

Move CharacterBody3D calls strictly into _physics_process rather than _process.
"#,
    )
    .unwrap();
    std::fs::write(
        pack_dir.join("decisions/dm-sqlite-sync.md"),
        r#"---
id: dm-sqlite-sync
title: "SQLite connection pooling vs single-writer sync"
type: decision_matrix
tags: [sqlite, concurrency]
summary: "Prefer one writer session plus read-only SQLite pool connections for concurrent reads."
---

# Decision Matrix
"#,
    )
    .unwrap();
}

#[test]
fn mounted_seam_pack_injects_budgeted_pack_cards_and_software_template_supports_convergence_record()
{
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let work_kb = tmp.path().join("work-kb");
    let pack_kb = tmp.path().join("rust-craft");

    let (init_code, _, init_err) = run_fes(
        tmp.path(),
        &cache,
        &["init", work_kb.to_str().unwrap(), "--template", "software"],
    );
    assert_eq!(init_code, 0, "init failed: {init_err}");
    write_seam_pack(&pack_kb);

    std::fs::write(
        tmp.path().join(".fes2-library.toml"),
        "library = \"dev-loop\"\n[kbs]\nwork = { path = \"work-kb\" }\nrust-craft = { path = \"rust-craft\", read_only = true }\n",
    )
    .unwrap();

    // 1. Create a lean 1-file convergence_record entry and verify 0 lint errors/warnings.
    let (cr_conv, _, err_conv) = run_fes(
        tmp.path(),
        &cache,
        &[
            "create",
            "-k",
            "work",
            "-t",
            "convergence_record",
            "--id",
            "conv-sqlite-read-pool",
            "--title",
            "SQLite read pool convergence",
            "-f",
            "dominant_risk=technical",
            "-b",
            "## Assumptions\nSingle-sync pulse drops latency 5x.\n## Eliminated\nPer-query sync rejected.",
        ],
    );
    assert_eq!(cr_conv, 0, "convergence_record create failed: {err_conv}");

    let (lint_code, lint_json, lint_err) = run_fes(tmp.path(), &cache, &["lint", "-k", "work"]);
    assert_eq!(lint_code, 0, "lint failed: {lint_err} / {lint_json}");
    assert_eq!(lint_json["error_count"], 0, "lint errors: {lint_json}");
    assert_eq!(lint_json["warning_count"], 0, "lint warnings: {lint_json}");

    // 2. Create a SQLite backlog_item and run `fes orient dev <id>`.
    let (cr_item, _, err_item) = run_fes(
        tmp.path(),
        &cache,
        &[
            "create",
            "-k",
            "work",
            "-t",
            "backlog_item",
            "--id",
            "t-sqlite-1",
            "--title",
            "Fix SQLite WAL startup contention",
            "-f",
            "kind=bug",
            "-f",
            "status=accepted",
            "--tag",
            "rust",
            "--tag",
            "sqlite",
            "-b",
            "Prevent SQLITE_BUSY on parallel CLI startup.",
        ],
    );
    assert_eq!(cr_item, 0, "backlog_item create failed: {err_item}");

    let (or_code, or_json, or_err) =
        run_fes(tmp.path(), &cache, &["orient", "dev", "work:t-sqlite-1"]);
    assert_eq!(or_code, 0, "orient dev failed: {or_err} / {or_json}");
    let cards = or_json["sections"]["pack_cards"]
        .as_array()
        .expect("pack_cards section emitted");
    assert!(!cards.is_empty(), "expected matching pack_cards: {or_json}");
    assert_eq!(
        cards[0]["id"], "fg-sqlite-wal",
        "SQLite footgun should rank #1: {cards:?}"
    );
    assert!(
        cards.iter().all(|c| c["id"] != "fg-godot-physics"),
        "unrelated Godot card should be filtered out when stack matches exist: {cards:?}"
    );
    // Strict <= 350 words (~<= 500 tokens) budget check across entire pack_cards section.
    let total_words: usize = cards
        .iter()
        .map(|c| {
            let t = c["title"].as_str().unwrap_or("");
            let s = c["snippet"].as_str().unwrap_or("");
            t.split_whitespace().count() + s.split_whitespace().count()
        })
        .sum();
    assert!(
        total_words <= 350,
        "pack_cards exceeded <=350-word (<=500-token) cap: {total_words} words"
    );

    // 3. Library-wide zero-arg `fes orient` also surfaces pack_cards from read-only Seam packs.
    let (lib_code, lib_json, lib_err) = run_fes(tmp.path(), &cache, &["orient"]);
    assert_eq!(lib_code, 0, "library orient failed: {lib_err} / {lib_json}");
    let lib_cards = lib_json["sections"]["pack_cards"]
        .as_array()
        .expect("library orient should emit pack_cards");
    assert!(!lib_cards.is_empty());
}
