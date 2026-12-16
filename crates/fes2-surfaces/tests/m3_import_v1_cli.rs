#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn run_fes(cwd: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_TRUSTED_LIBRARY_FILES")
        .arg("-C")
        .arg(cwd)
        .args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

struct CliImportFixture {
    _tmp: TempDir,
    cache: std::path::PathBuf,
    fake_home: std::path::PathBuf,
    run_cwd: std::path::PathBuf,
    fes_cfg: std::path::PathBuf,
    v1_cfg: std::path::PathBuf,
}

fn seed_cli_import_v1_fixture() -> CliImportFixture {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let fake_home = tmp.path().join("home");
    let cfg_dir = tmp.path().join("legacy");
    let run_cwd = tmp.path().join("runner");
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&cfg_dir).unwrap();
    std::fs::create_dir_all(&run_cwd).unwrap();

    let kb_one = fake_home.join("kbs").join("one-folder");
    let kb_two = cfg_dir.join("sub").join("two-folder");
    let kb_sib = tmp.path().join("sibling-kb");
    for dir in [&kb_one, &kb_two, &kb_sib] {
        let (c, _, e) = run_fes(
            tmp.path(),
            &[],
            &["init", dir.to_str().unwrap(), "--template", "notes"],
        );
        assert_eq!(c, 0, "init stderr: {e}");
    }

    let fes_cfg = tmp.path().join("fes-cfg").join("config.toml");
    std::fs::create_dir_all(fes_cfg.parent().unwrap()).unwrap();
    std::fs::write(
        &fes_cfg,
        format!(
            "default_library = \"main\"\ntop_flag = \"keep\"\n\n[libraries.sibling]\nsib = \"{}\"\n",
            kb_sib.display()
        ),
    )
    .unwrap();

    let v1_cfg = cfg_dir.join("config.yaml");
    std::fs::write(
        &v1_cfg,
        r#"knowledge_bases:
  - name: custom-one
    path: ~/kbs/one-folder
    description: First KB
  - name: custom-two
    path: ./sub/two-folder
    read_only: true
  - name: missing-kb
    path: ./missing-dir
"#,
    )
    .unwrap();

    CliImportFixture {
        _tmp: tmp,
        cache,
        fake_home,
        run_cwd,
        fes_cfg,
        v1_cfg,
    }
}

#[test]
fn cli_kb_import_v1_formats_dry_run_skip_missing_and_preserves_siblings() {
    let fx = seed_cli_import_v1_fixture();
    let envs = [
        ("FES2_CONFIG", fx.fes_cfg.to_str().unwrap()),
        ("FES2_CACHE_DIR", fx.cache.to_str().unwrap()),
        ("HOME", fx.fake_home.to_str().unwrap()),
    ];

    // Without --skip-missing, missing path fails cleanly
    let (err_code, _, err_json) = run_fes(
        &fx.run_cwd,
        &envs,
        &["kb", "import-v1", fx.v1_cfg.to_str().unwrap(), "--json"],
    );
    assert_ne!(err_code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&err_json).unwrap()["error"]["code"],
        "KB_NOT_FOUND"
    );

    // Dry-run in text format previews actions and does not modify config.toml
    let before_cfg = std::fs::read_to_string(&fx.fes_cfg).unwrap();
    let (dc, d_text, de) = run_fes(
        &fx.run_cwd,
        &envs,
        &[
            "kb",
            "import-v1",
            fx.v1_cfg.to_str().unwrap(),
            "--dry-run",
            "--skip-missing",
            "--format",
            "text",
        ],
    );
    assert_eq!(dc, 0, "dry-run stderr: {de}");
    assert!(d_text.contains("[dry-run]"), "{d_text}");
    assert!(d_text.contains("custom-one [added]"), "{d_text}");
    assert!(d_text.contains("custom-two [added]"), "{d_text}");
    assert!(d_text.contains("missing-kb [skipped]"), "{d_text}");
    assert_eq!(std::fs::read_to_string(&fx.fes_cfg).unwrap(), before_cfg);

    // Apply in JSON format
    let (ac, a_json, ae) = run_fes(
        &fx.run_cwd,
        &envs,
        &[
            "kb",
            "import-v1",
            fx.v1_cfg.to_str().unwrap(),
            "--skip-missing",
            "--format",
            "json",
        ],
    );
    assert_eq!(ac, 0, "apply stderr: {ae}");
    let parsed: Value = serde_json::from_str(&a_json).unwrap();
    assert_eq!(parsed["library"], "main");
    assert_eq!(parsed["dry_run"], false);
    assert_eq!(parsed["added_count"], 2);
    assert_eq!(parsed["skipped_count"], 1);

    // Re-running in markdown format reports existing entries
    let (mc, md_out, me) = run_fes(
        &fx.run_cwd,
        &envs,
        &[
            "kb",
            "import-v1",
            fx.v1_cfg.to_str().unwrap(),
            "--skip-missing",
            "--format",
            "markdown",
        ],
    );
    assert_eq!(mc, 0, "markdown stderr: {me}");
    assert!(
        md_out.contains("## Import v1 Registry (`main`)"),
        "{md_out}"
    );
    assert!(md_out.contains("| `custom-one` | existing |"), "{md_out}");
    assert!(md_out.contains("| `missing-kb` | skipped |"), "{md_out}");

    // Verify sibling config preserved
    let final_cfg = std::fs::read_to_string(&fx.fes_cfg).unwrap();
    assert!(final_cfg.contains("top_flag = \"keep\""), "{final_cfg}");
    assert!(final_cfg.contains("[libraries.sibling]"), "{final_cfg}");
}

#[test]
fn cli_kb_import_v1_rejects_malformed_yaml() {
    let tmp = TempDir::new().unwrap();
    let bad_cfg = tmp.path().join("broken.yaml");
    std::fs::write(&bad_cfg, "knowledge_bases: [unclosed\n").unwrap();
    let fes_cfg = tmp.path().join("config.toml");

    let (code, _, err_out) = run_fes(
        tmp.path(),
        &[("FES2_CONFIG", fes_cfg.to_str().unwrap())],
        &["kb", "import-v1", bad_cfg.to_str().unwrap(), "--json"],
    );
    assert_ne!(code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&err_out).unwrap()["error"]["code"],
        "SCHEMA_MISMATCH"
    );
}
