use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, Value, String), Box<dyn std::error::Error>> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("FES2_FORMAT", "json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()?;
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let raw = if stdout.trim().is_empty() {
        &stderr
    } else {
        &stdout
    };
    let val = serde_json::from_str(raw).unwrap_or(Value::Null);
    Ok((code, val, stderr))
}

#[test]
fn cli_meta_verify_rejects_empty_source_tier_blank_source_and_accepts_wf5_local_citation(
) -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("cli_s3");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        concat!(
            "version: 2\nname: cli_s3\n",
            "epistemic:\n  require_primary_tier: true\n",
            "types:\n  claim:\n    fields:\n      status: { type: text }\n",
        ),
    )?;

    let (c, _, e) = run_fes(
        &kb_dir,
        &[
            "create",
            "--type",
            "claim",
            "--id",
            "c-1",
            "--title",
            "Stage3 CLI Claim",
        ],
    )?;
    assert_eq!(c, 0, "stderr={e}");

    // Empty `--source-tier ""` must not be silently dropped by CLI conversion.
    let (c_empty_tier, out_empty_tier, _) = run_fes(
        &kb_dir,
        &[
            "meta",
            "verify",
            "c-1",
            "--source",
            "https://sec.gov/filing/1",
            "--source-tier",
            "",
            "--note",
            "empty tier",
        ],
    )?;
    assert_eq!(c_empty_tier, 1);
    assert_eq!(out_empty_tier["error"]["code"], "VALIDATION_FAILED");

    // Whitespace `--source "   "` with `--source-tier 1A` must fail with VALIDATION_FAILED.
    let (c_blank_src, out_blank_src, _) = run_fes(
        &kb_dir,
        &[
            "meta",
            "verify",
            "c-1",
            "--source",
            "   ",
            "--source-tier",
            "1A",
            "--note",
            "blank source",
        ],
    )?;
    assert_eq!(c_blank_src, 1);
    assert_eq!(out_blank_src["error"]["code"], "VALIDATION_FAILED");

    // WF5-style `"local: documents/foo.txt"` succeeds and promotes to verified.
    let (c_ok, out_ok, e_ok) = run_fes(
        &kb_dir,
        &[
            "meta",
            "verify",
            "c-1",
            "--source",
            "local: documents/foo.txt",
            "--source-tier",
            "1A",
            "--note",
            "wf5 local citation",
        ],
    )?;
    assert_eq!(c_ok, 0, "stderr={e_ok}");
    assert_eq!(out_ok["epistemic"]["state"], "verified");
    assert_eq!(out_ok["epistemic"]["verified_anchors"], 1);
    Ok(())
}
