#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_fes");
    let out = Command::new(bin)
        .arg("-C")
        .arg(cwd)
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
fn cli_migrate_dry_run_and_out_json_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-kb");
    let out = tmp.path().join("migrated-kb");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("entry.md"),
        "---\nid: legacy-1\ntitle: Legacy One\ntype: note\nsources:\n  - title: Official Filing\n    url: https://www.sec.gov/filing/1\n    tier: \"1\"\nlast_verified: 2026-09-01\nverification: source-verified\n---\n\n# Legacy One\n\nBody text.\n",
    )
    .unwrap();

    let (dry_code, dry_out, dry_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(dry_code, 0, "stderr: {dry_err}");
    let dry_json: Value = serde_json::from_str(&dry_out).unwrap();
    assert_eq!(dry_json["dry_run"], true);
    assert_eq!(dry_json["entries_migrated"], 1);
    assert!(!src.join("kb.yaml").exists());

    let (mig_code, mig_out, mig_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--name",
            "clean-kb",
            "--format",
            "json",
        ],
    );
    assert_eq!(mig_code, 0, "stderr: {mig_err}");
    let mig_json: Value = serde_json::from_str(&mig_out).unwrap();
    assert_eq!(mig_json["kbs_migrated"][0], "clean-kb");
    assert_eq!(mig_json["entries_migrated"], 1);
    assert_eq!(mig_json["meta_records_written"], 1);

    let (get_code, get_out, get_err) = run_fes(&out, &["get", "legacy-1", "--format", "json"]);
    assert_eq!(get_code, 0, "stderr: {get_err}");
    let got: Value = serde_json::from_str(&get_out).unwrap();
    assert_eq!(got["epistemic"]["state"], "verified");
    assert_eq!(got["epistemic"]["stale_anchors"], 0);
}

#[test]
fn cli_migrate_help_and_normalize_types_type_map_dry_run_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let (help_code, help_out, help_err) = run_fes(tmp.path(), &["migrate", "--help"]);
    assert_eq!(help_code, 0, "stderr: {help_err}");
    assert!(
        help_out.contains("--normalize-types"),
        "help missing --normalize-types: {help_out}"
    );
    assert!(
        help_out.contains("--type-map"),
        "help missing --type-map: {help_out}"
    );

    let src = tmp.path().join("legacy-cli");
    let out = tmp.path().join("migrated-cli");
    std::fs::create_dir_all(src.join("notes")).unwrap();
    std::fs::create_dir_all(src.join("datasets")).unwrap();

    std::fs::write(
        src.join("kb.yaml"),
        "name: cli-kb\nignore_globs:\n  - \"datasets/**\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("datasets/raw.md"),
        "---\nid: [broken\n---\nIgnored.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/n1.md"),
        "---\n# Header comment\nid: n1\ntitle: One\ntype: research_note\nz_key: last\na_key: first\n---\n\nBody 1.\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/n2.md"),
        "---\nid: n2\ntitle: Two\ntype: legacy_memo\n---\n\nBody 2.\n",
    )
    .unwrap();
    let map_file = tmp.path().join("map.yaml");
    std::fs::write(&map_file, "legacy_memo: note\n").unwrap();

    let (dry_code, dry_out, dry_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "text",
        ],
    );
    assert_eq!(dry_code, 0, "stderr: {dry_err}");
    assert!(dry_out.contains("types_normalized=2"), "dry_out={dry_out}");
    assert!(
        dry_out.contains("-type: research_note") && dry_out.contains("+type: research-note"),
        "dry_out={dry_out}"
    );
    assert!(!out.exists());

    let (mig_code, mig_out, mig_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            src.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(mig_code, 0, "stderr: {mig_err}");
    let mig_json: Value = serde_json::from_str(&mig_out).unwrap();
    assert_eq!(mig_json["types_normalized"], 2);
    assert_eq!(mig_json["files_scanned"], 2);

    let (lint_code, lint_out, lint_err) = run_fes(&out, &["lint", "--format", "json"]);
    assert_eq!(lint_code, 0, "stderr: {lint_err}; out: {lint_out}");

    let (idem_code, idem_out, idem_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            out.to_str().unwrap(),
            "--in-place",
            "--normalize-types",
            "--type-map",
            map_file.to_str().unwrap(),
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(idem_code, 0, "stderr: {idem_err}");
    let idem_json: Value = serde_json::from_str(&idem_out).unwrap();
    assert_eq!(idem_json["types_normalized"], 0);
    assert_eq!(idem_json["entries_migrated"], 0);
    assert!(idem_json.get("diffs").is_none());
}
