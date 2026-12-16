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
