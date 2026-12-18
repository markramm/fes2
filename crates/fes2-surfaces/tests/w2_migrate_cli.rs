#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let bin = env!("CARGO_BIN_EXE_fes");
    let out = Command::new(bin)
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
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
fn cli_migrate_dry_run_out_and_inline_json_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("legacy-kb");
    let out = tmp.path().join("migrated-kb");
    let inlined = tmp.path().join("inlined-kb");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("kb.yaml"),
        "version: 1\nmeta_format_version: 1\nname: clean-kb\ntypes:\n  note:\n    meta_fields:\n      - sources[].verified\n    fields:\n      sources:\n        type: list\n",
    )
    .unwrap();
    std::fs::write(
        src.join("entry.md"),
        "---\nid: legacy-1\ntitle: Legacy One\ntype: note\nsources:\n  - title: Official Filing\n    url: https://www.sec.gov/filing/1\n    verified: true\n---\n\n# Legacy One\n\nBody text.\n",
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
    assert!(!out.exists());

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
    assert_eq!(mig_json["moved_fields"]["sources[].verified"], 1);

    let (get_code, get_out, get_err) = run_fes(
        &out,
        &["get", "legacy-1", "--with-meta-fields", "--format", "json"],
    );
    assert_eq!(get_code, 0, "stderr: {get_err}");
    let got: Value = serde_json::from_str(&get_out).unwrap();
    assert_eq!(got["meta_fields"]["sources"][0]["verified"], true);
    assert_eq!(got["epistemic"]["stale_anchors"], 0);

    let (inl_code, inl_out, inl_err) = run_fes(
        tmp.path(),
        &[
            "migrate",
            out.to_str().unwrap(),
            "--inline",
            "--out",
            inlined.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(inl_code, 0, "stderr: {inl_err}");
    let inl_json: Value = serde_json::from_str(&inl_out).unwrap();
    assert_eq!(inl_json["entries_migrated"], 1);
    let restored = std::fs::read_to_string(inlined.join("entry.md")).unwrap();
    assert!(
        restored.contains("verified: true") || restored.contains("\"verified\":true"),
        "restored={restored}"
    );
}

#[test]
fn cli_migrate_help_and_retired_legacy_flags_point_to_legacy_tools() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("kb");
    std::fs::create_dir_all(&src).unwrap();
    let (help_code, help_out, help_err) = run_fes(tmp.path(), &["migrate", "--help"]);
    assert_eq!(help_code, 0, "stderr: {help_err}");
    assert!(
        help_out.contains("--inline"),
        "help missing --inline: {help_out}"
    );
    assert!(
        help_out.contains("scripts/fes2-legacy-tools.py"),
        "help missing legacy tools note: {help_out}"
    );
    assert!(
        !help_out.contains("--pin-ids"),
        "retired --pin-ids should be hidden from --help: {help_out}"
    );

    for (args, expected_needle) in [
        (
            vec![
                "migrate",
                src.to_str().unwrap(),
                "--pin-ids",
                "--dry-run",
                "--format",
                "json",
            ],
            "scripts/fes2-legacy-tools.py pin-ids",
        ),
        (
            vec![
                "migrate",
                src.to_str().unwrap(),
                "--qualify-cross-kb-links",
                "--dry-run",
                "--format",
                "json",
            ],
            "scripts/fes2-legacy-tools.py qualify-cross-kb-links",
        ),
        (
            vec![
                "migrate",
                src.to_str().unwrap(),
                "--normalize-types",
                "--dry-run",
                "--format",
                "json",
            ],
            "aliases:",
        ),
    ] {
        let (code, _, stderr) = run_fes(tmp.path(), &args);
        assert_eq!(code, 2, "expected exit 2 for {args:?}, stderr={stderr}");
        let err_json: Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(err_json["error"]["code"], "INVALID_ARGUMENT");
        assert!(
            err_json["error"]["suggestion"]
                .as_str()
                .unwrap_or("")
                .contains(expected_needle),
            "missing '{expected_needle}' in {err_json}"
        );
    }
}
