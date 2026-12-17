//! Regression tests for cold-review fixes on `cutover-v1-id-and-type-name-compatibility`:
//! - Direct `.kb/meta/<UPPER>.jsonl` backward compatibility & case-only duplicate detection
//! - Duplicate-entry delete preserves surviving entry's `.kb/meta/` ledger (no tombstone/purge)
//! - Queue alias resolution, unknown-type rejection in `queue ready -t`, and path-disambiguated
//!   duplicate queue mutations
//! - `--pin-ids --max-entries` avoiding collisions with existing IDs in excluded files

use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes")
}

fn run_fes(dir: &Path, cache: &Path, args: &[&str]) -> TestResult<(i32, Value, String)> {
    let out = Command::new(fes_bin())
        .current_dir(dir)
        .env("FES2_CACHE_DIR", cache)
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_CONFIG")
        .arg("--format")
        .arg("json")
        .args(args)
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    let raw = if stdout.trim().is_empty() {
        stderr.as_str()
    } else {
        stdout.as_str()
    };
    let parsed: Value = serde_json::from_str(raw)
        .unwrap_or_else(|_| serde_json::json!({ "raw_stdout": stdout, "raw_stderr": stderr }));
    Ok((code, parsed, stderr))
}

fn run_fes_ok(dir: &Path, cache: &Path, args: &[&str]) -> TestResult<Value> {
    let (code, val, stderr) = run_fes(dir, cache, args)?;
    if code != 0 {
        return Err(format!("fes {args:?} failed (exit {code}): {val}\nstderr: {stderr}").into());
    }
    Ok(val)
}

#[test]
fn uppercase_meta_filename_compat_and_case_only_duplicate_detection() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("docs");
    let cache = tmp.path().join("cache");
    fs::create_dir_all(&kb_dir)?;
    fs::write(
        kb_dir.join("kb.yaml"),
        "schema_version: 2\nkb:\n  name: docs\ntypes:\n  adr:\n    fields: {}\n",
    )?;
    fs::write(
        kb_dir.join("ADR-0001.md"),
        "---\nid: ADR-0001\ntitle: Legacy Uppercase ADR\ntype: adr\n---\n\nBody.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;

    // Appending meta writes direct `.kb/meta/ADR-0001.jsonl` (no %41..%5A percent-encoding)
    run_fes_ok(
        &kb_dir,
        &cache,
        &["meta", "log", "ADR-0001", "--note", "legacy meta check"],
    )?;
    let meta_path = kb_dir.join(".kb").join("meta").join("ADR-0001.jsonl");
    assert!(
        meta_path.exists(),
        "expected direct uppercase meta file at {}",
        meta_path.display()
    );
    let meta_out = run_fes_ok(&kb_dir, &cache, &["meta", "list", "ADR-0001"])?;
    assert_eq!(meta_out["records"].as_array().map(Vec::len), Some(1));

    // `create` refuses case-only colliding ID `adr-0001` with DUPLICATE_ID
    let (code, err_val, _) = run_fes(
        &kb_dir,
        &cache,
        &[
            "create",
            "-t",
            "adr",
            "--id",
            "adr-0001",
            "--title",
            "Lowercase Collision",
        ],
    )?;
    assert_ne!(code, 0);
    assert_eq!(err_val["error"]["code"], "DUPLICATE_ID");

    // Pre-existing case-only duplicate on disk is caught by `lint` as `duplicate_id`
    fs::write(
        kb_dir.join("adr-0001-lower.md"),
        "---\nid: adr-0001\ntitle: Case Colliding File\ntype: adr\n---\n\nConflict.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;
    let (lint_code, lint_val, _) = run_fes(&kb_dir, &cache, &["lint"])?;
    assert_ne!(lint_code, 0);
    let dup_count = lint_val["findings"].as_array().map_or(0, |arr| {
        arr.iter().filter(|f| f["rule"] == "duplicate_id").count()
    });
    assert_eq!(
        dup_count, 2,
        "expected duplicate_id findings for both case-only colliding files: {lint_val}"
    );
    Ok(())
}

#[test]
fn deleting_duplicate_file_preserves_surviving_entry_meta_ledger() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("notes");
    let cache = tmp.path().join("cache");
    fs::create_dir_all(&kb_dir)?;
    fs::write(
        kb_dir.join("kb.yaml"),
        "schema_version: 2\nkb:\n  name: notes\ntypes:\n  note:\n    fields: {}\n",
    )?;
    fs::write(
        kb_dir.join("a.md"),
        "---\nid: shared-1\ntitle: Surviving Note\ntype: note\n---\n\nPrimary body.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;
    run_fes_ok(
        &kb_dir,
        &cache,
        &["meta", "log", "shared-1", "--note", "keep this record"],
    )?;

    // Introduce two extra duplicates sharing `shared-1`
    fs::write(
        kb_dir.join("b.md"),
        "---\nid: shared-1\ntitle: Duplicate B\ntype: note\n---\n\nDup B.\n",
    )?;
    fs::write(
        kb_dir.join("c.md"),
        "---\nid: shared-1\ntitle: Duplicate C\ntype: note\n---\n\nDup C.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;

    // Delete `b.md` without --purge-meta -> must NOT append delete tombstone to shared-1.jsonl
    run_fes_ok(&kb_dir, &cache, &["delete", "b.md", "--force"])?;
    assert!(!kb_dir.join("b.md").exists());
    assert!(kb_dir.join("a.md").exists());

    // Delete `c.md` WITH --purge-meta -> must NOT delete shared-1.jsonl since a.md survives
    run_fes_ok(
        &kb_dir,
        &cache,
        &["delete", "c.md", "--force", "--purge-meta"],
    )?;
    assert!(!kb_dir.join("c.md").exists());
    assert!(kb_dir.join("a.md").exists());

    let meta_path = kb_dir.join(".kb").join("meta").join("shared-1.jsonl");
    assert!(meta_path.exists(), "surviving entry's meta file was purged");
    let meta_out = run_fes_ok(&kb_dir, &cache, &["meta", "list", "shared-1"])?;
    let records = meta_out["records"]
        .as_array()
        .ok_or("missing meta records")?;
    assert_eq!(
        records.len(),
        1,
        "expected exactly 1 surviving meta record (no tombstone): {meta_out}"
    );
    assert_eq!(records[0]["record"]["note"], "keep this record");
    Ok(())
}

fn init_queue_compat_kb(kb_dir: &Path) -> TestResult {
    fs::create_dir_all(kb_dir)?;
    fs::write(
        kb_dir.join("kb.yaml"),
        r#"schema_version: 2
kb:
  name: work
types:
  task:
    aliases: [work_item]
    protocols:
      claimable: {}
    state_machine:
      field: status
      initial: open
      states: [open, in_progress, done]
      settled: [done]
    fields:
      status:
        type: select
        options: [open, in_progress, done]
        default: open
      assignee:
        type: text
"#,
    )?;
    Ok(())
}

#[test]
fn queue_supports_type_aliases_and_rejects_unknown_type() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("work");
    let cache = tmp.path().join("cache");
    init_queue_compat_kb(&kb_dir)?;
    fs::write(
        kb_dir.join("aliased.md"),
        "---\nid: t-alias\ntitle: Legacy Aliased Task\ntype: work_item\nstatus: open\n---\n\nWork.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;

    let ready_alias = run_fes_ok(&kb_dir, &cache, &["queue", "ready", "-t", "work_item"])?;
    let ready_ids: Vec<&str> = ready_alias["items"]
        .as_array()
        .ok_or("missing ready items")?
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert!(
        ready_ids.contains(&"t-alias"),
        "expected aliased entry in queue ready: {ready_alias}"
    );

    let (bad_code, bad_val, _) = run_fes(&kb_dir, &cache, &["queue", "ready", "-t", "bogus_type"])?;
    assert_ne!(bad_code, 0);
    assert_eq!(bad_val["error"]["code"], "INVALID_ARGUMENT");

    run_fes_ok(
        &kb_dir,
        &cache,
        &["queue", "claim", "t-alias", "--worker", "alice"],
    )?;
    run_fes_ok(
        &kb_dir,
        &cache,
        &[
            "queue",
            "transition",
            "t-alias",
            "done",
            "--worker",
            "alice",
        ],
    )?;
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "t-alias"])?["fields"]["status"],
        "done"
    );
    Ok(())
}

#[test]
fn queue_mutations_on_path_disambiguated_duplicates_target_exact_file() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("work");
    let cache = tmp.path().join("cache");
    init_queue_compat_kb(&kb_dir)?;
    fs::write(
        kb_dir.join("dup-a.md"),
        "---\nid: t-dup\ntitle: Primary Duplicate\ntype: task\nstatus: open\n---\n\nPrimary.\n",
    )?;
    fs::write(
        kb_dir.join("dup-b.md"),
        "---\nid: t-dup\ntitle: Secondary Duplicate\ntype: task\nstatus: open\n---\n\nSecondary.\n",
    )?;
    run_fes_ok(&kb_dir, &cache, &["sync"])?;

    run_fes_ok(
        &kb_dir,
        &cache,
        &["queue", "claim", "dup-b.md", "--worker", "bob", "--durable"],
    )?;
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "dup-a.md"])?["fields"]["status"],
        "open",
        "primary duplicate dup-a.md must not be mutated when claiming dup-b.md"
    );
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "dup-b.md"])?["fields"]["status"],
        "in_progress"
    );

    run_fes_ok(
        &kb_dir,
        &cache,
        &["queue", "transition", "dup-b.md", "done", "--worker", "bob"],
    )?;
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "dup-a.md"])?["fields"]["status"],
        "open",
        "primary duplicate dup-a.md must remain open after transitioning dup-b.md"
    );
    assert_eq!(
        run_fes_ok(&kb_dir, &cache, &["get", "dup-b.md"])?["fields"]["status"],
        "done"
    );
    Ok(())
}

#[test]
fn migrate_pin_ids_max_entries_scans_excluded_existing_ids() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("legacy");
    let cache = tmp.path().join("cache");
    fs::create_dir_all(&kb_dir)?;
    fs::write(
        kb_dir.join("kb.yaml"),
        "schema_version: 1\nkb:\n  name: legacy\ntypes:\n  note:\n    fields: {}\n",
    )?;
    // `a.md` sorts first and has no `id:`, whose title-slug would be `shared-title`
    fs::write(
        kb_dir.join("a.md"),
        "---\ntitle: Shared Title\ntype: note\n---\n\nFirst.\n",
    )?;
    // `z.md` sorts second (excluded by --max-entries=1) and ALREADY owns `id: shared-title`
    fs::write(
        kb_dir.join("z.md"),
        "---\nid: shared-title\ntitle: Existing Owner\ntype: note\n---\n\nSecond.\n",
    )?;

    let out = run_fes_ok(
        &kb_dir,
        &cache,
        &[
            "migrate",
            kb_dir.to_str().ok_or("utf8")?,
            "--pin-ids",
            "--id-strategy",
            "title-slug",
            "--max-entries",
            "1",
            "--dry-run",
        ],
    )?;
    let changes = out["id_changes"].as_array().ok_or("missing id_changes")?;
    assert_eq!(changes.len(), 1);
    assert_ne!(
        changes[0]["pinned_id"], "shared-title",
        "pinned ID must avoid colliding with existing ID in file excluded by --max-entries: {out}"
    );
    assert_eq!(changes[0]["pinned_id"], "shared-title-2");
    Ok(())
}
