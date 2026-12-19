use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use tempfile::TempDir;

fn run_fes(
    kb_dir: &Path,
    cache_dir: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    stdin_data: Option<&str>,
) -> std::io::Result<Output> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env("FES2_CACHE_DIR", cache_dir)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_ACTOR")
        .env_remove("FES2_AUTHOR")
        .env("USER", "default-user")
        .arg("-C")
        .arg(kb_dir)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn()?;
    if let Some(payload) = stdin_data {
        if let Some(mut sin) = child.stdin.take() {
            sin.write_all(payload.as_bytes())?;
        }
    }
    child.wait_with_output()
}

fn run_fes_json(
    kb_dir: &Path,
    cache_dir: &Path,
    args: &[&str],
    extra_env: &[(&str, &str)],
    stdin_data: Option<&str>,
) -> Result<serde_json::Value, String> {
    let out = run_fes(kb_dir, cache_dir, args, extra_env, stdin_data)
        .map_err(|e| format!("spawn failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "command {:?} failed ({:?}): {}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid JSON output: {e}"))
}

fn init_notes_kb() -> Result<(TempDir, PathBuf, PathBuf), String> {
    let tmp = TempDir::new().map_err(|e| format!("tempdir: {e}"))?;
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let kb_str = kb_dir.to_string_lossy().into_owned();
    let _ = run_fes_json(
        tmp.path(),
        &cache_dir,
        &["init", &kb_str, "--name", "erg", "--template", "notes"],
        &[],
        None,
    )?;
    Ok((tmp, kb_dir, cache_dir))
}

#[test]
fn non_tty_auto_json_env_override_and_conflict_refusal() {
    let (_tmp, kb_dir, cache_dir) = init_notes_kb().unwrap();

    let parsed = run_fes_json(&kb_dir, &cache_dir, &["schema"], &[], None).unwrap();
    assert_eq!(parsed["kbs"][0]["kb"], "erg");
    assert!(parsed["kbs"][0]["types"]["claim"]["states"].is_array());

    let schema_text = run_fes(
        &kb_dir,
        &cache_dir,
        &["--format", "text", "schema"],
        &[],
        None,
    )
    .unwrap();
    assert!(schema_text.status.success());
    let txt = String::from_utf8(schema_text.stdout).unwrap();
    assert!(txt.contains("kb: erg"));
    assert!(txt.contains("states: [hypothesis, supported, verified, contested, refuted]"));

    let schema_yaml = run_fes(
        &kb_dir,
        &cache_dir,
        &["schema"],
        &[("FES2_FORMAT", "yaml")],
        None,
    )
    .unwrap();
    assert!(schema_yaml.status.success());
    let yaml_val: serde_json::Value = fes2_model::yaml::from_slice(&schema_yaml.stdout).unwrap();
    assert_eq!(yaml_val["kbs"][0]["kb"].as_str(), Some("erg"));

    let conflict = run_fes(
        &kb_dir,
        &cache_dir,
        &["--json", "--jsonl", "schema"],
        &[],
        None,
    )
    .unwrap();
    assert_eq!(conflict.status.code(), Some(2));
}

#[test]
fn body_file_stdin_and_patch_content_file_work_end_to_end() {
    let (tmp, kb_dir, cache_dir) = init_notes_kb().unwrap();
    let initial_body = "## Evidence\n\nPrimary finding confirmed. ^b1\n\n## Notes\n\nOld text.\n";
    let created = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "claim",
            "--title",
            "Benchmark Target",
            "--body-file",
            "-",
        ],
        &[],
        Some(initial_body),
    )
    .unwrap();
    let hash1 = created["content_hash"].as_str().unwrap().to_owned();

    let patch_file = tmp.path().join("notes.md");
    std::fs::write(&patch_file, "Updated section via content-file.\n").unwrap();
    let patch_path_str = patch_file.to_string_lossy().into_owned();
    let patched = run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "patch",
            "benchmark-target",
            "--expect-hash",
            &hash1,
            "--replace-section",
            "Notes",
            "--content-file",
            &patch_path_str,
        ],
        &[],
        None,
    )
    .unwrap();
    assert_eq!(patched["changed"], true);

    let got = run_fes_json(&kb_dir, &cache_dir, &["get", "benchmark-target"], &[], None).unwrap();
    assert!(got["body"]
        .as_str()
        .unwrap()
        .contains("Updated section via content-file."));
}

#[test]
fn actor_anchor_shorthands_challenge_and_meta_resolve() {
    let (_tmp, kb_dir, cache_dir) = init_notes_kb().unwrap();
    let body = "## Evidence\n\nPrimary finding confirmed. ^b1\n";
    let create_args = [
        "create",
        "-t",
        "claim",
        "--title",
        "Anchor Resolve Target",
        "--body",
        body,
    ];
    run_fes_json(&kb_dir, &cache_dir, &create_args, &[], None).unwrap();

    let verify_b = [
        "meta",
        "verify",
        "anchor-resolve-target",
        "--target",
        "^b1",
        "--source",
        "primary-audit.log",
        "--note",
        "Block ok",
    ];
    let vb = run_fes_json(
        &kb_dir,
        &cache_dir,
        &verify_b,
        &[("FES2_ACTOR", "reviewer-bot")],
        None,
    )
    .unwrap();
    assert_eq!(vb["epistemic"]["state"], "verified");
    assert_eq!(vb["records"][0]["record"]["author"], "reviewer-bot");
    assert_eq!(vb["records"][0]["record"]["target"], "block:^b1");

    let verify_h = [
        "meta",
        "verify",
        "anchor-resolve-target",
        "--target",
        "#Evidence",
        "--source",
        "primary-audit.log",
        "--note",
        "Heading ok",
    ];
    let vh = run_fes_json(&kb_dir, &cache_dir, &verify_h, &[], None).unwrap();
    assert_eq!(vh["records"][1]["record"]["target"], "heading:evidence");

    let chal = [
        "meta",
        "challenge",
        "anchor-resolve-target",
        "--target",
        "^b1",
        "--note",
        "Discrepancy",
    ];
    let ch = run_fes_json(&kb_dir, &cache_dir, &chal, &[], None).unwrap();
    assert_eq!(ch["epistemic"]["state"], "contested");
    let ch_id = ch["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["record"]["kind"] == "challenge")
        .unwrap()["record"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let res_args = [
        "meta",
        "resolve",
        "anchor-resolve-target",
        "--challenge",
        &ch_id,
        "--note",
        "Fixed",
    ];
    let res = run_fes_json(&kb_dir, &cache_dir, &res_args, &[], None).unwrap();
    assert_eq!(res["epistemic"]["state"], "verified");

    let dup_args = [
        "meta",
        "resolve",
        "anchor-resolve-target",
        "--challenge",
        &ch_id,
        "--note",
        "Dup",
    ];
    let dup = run_fes(&kb_dir, &cache_dir, &dup_args, &[], None).unwrap();
    assert!(!dup.status.success());
}

#[test]
fn delete_dry_run_previews_diff_without_removing_files() {
    let (_tmp, kb_dir, cache_dir) = init_notes_kb().unwrap();
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "create",
            "-t",
            "claim",
            "--title",
            "Delete Preview",
            "--body",
            "Body.",
        ],
        &[],
        None,
    )
    .unwrap();
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &[
            "meta",
            "verify",
            "delete-preview",
            "--source",
            "audit.log",
            "--note",
            "Checked",
        ],
        &[],
        None,
    )
    .unwrap();

    let md_path = kb_dir.join("claims").join("delete-preview.md");
    let meta_path = kb_dir.join(".kb").join("meta").join("delete-preview.jsonl");
    assert!(md_path.is_file() && meta_path.is_file());

    let del_dry = run_fes_json(
        &kb_dir,
        &cache_dir,
        &["delete", "delete-preview", "--force", "--dry-run"],
        &[],
        None,
    )
    .unwrap();
    assert_eq!(del_dry["dry_run"], true);
    assert!(del_dry["diff"].as_str().unwrap().contains("-title:"));
    assert!(md_path.is_file() && meta_path.is_file());

    let hash = del_dry["content_hash"].as_str().unwrap().to_owned();
    run_fes_json(
        &kb_dir,
        &cache_dir,
        &["delete", "delete-preview", "--expect-hash", &hash],
        &[],
        None,
    )
    .unwrap();
    assert!(!md_path.exists() && meta_path.is_file());
    let meta_after = std::fs::read_to_string(&meta_path).unwrap();
    assert!(meta_after.contains("\"tombstone\":true"));
}
