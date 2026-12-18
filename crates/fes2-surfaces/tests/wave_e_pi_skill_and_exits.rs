#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

fn run_fes_env(cwd: &Path, envs: &[(&str, &str)], args: &[&str]) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.env_remove("FES2_CONFIG").env_remove("FES2_LIBRARY");
    cmd.arg("-C").arg(cwd);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.args(args).output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn pi_skill_install_locations_and_idempotency() {
    let tmp = TempDir::new().unwrap();
    let workspace = tmp.path().join("ws");
    let custom_dir = tmp.path().join("custom");
    let fake_home = tmp.path().join("home");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::create_dir_all(&fake_home).unwrap();

    // Default project-local install: .pi/skills/fes2/SKILL.md
    let (code, out, err) = run_fes_env(
        &workspace,
        &[],
        &["skill", "install", "--target", "pi", "--json"],
    );
    assert_eq!(code, 0, "stderr: {err}");
    let parsed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["target"], "pi");
    let local_skill = workspace.join(".pi/skills/fes2/SKILL.md");
    let content = std::fs::read_to_string(&local_skill).unwrap();

    // Idempotent reinstall with --project
    let (code2, _, err2) = run_fes_env(
        &workspace,
        &[],
        &["skill", "install", "--target", "pi", "--project"],
    );
    assert_eq!(code2, 0, "stderr: {err2}");
    assert_eq!(std::fs::read_to_string(&local_skill).unwrap(), content);

    // --dir override writes <dir>/.pi/skills/fes2/SKILL.md
    let (dir_code, _, dir_err) = run_fes_env(
        &workspace,
        &[],
        &[
            "skill",
            "install",
            "--target",
            "pi",
            "--dir",
            custom_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(dir_code, 0, "stderr: {dir_err}");
    assert_eq!(
        std::fs::read_to_string(custom_dir.join(".pi/skills/fes2/SKILL.md")).unwrap(),
        content
    );

    // --global writes $HOME/.pi/agent/skills/fes2/SKILL.md
    let (glob_code, _, glob_err) = run_fes_env(
        &workspace,
        &[("HOME", fake_home.to_str().unwrap())],
        &["skill", "install", "--target", "pi", "--global"],
    );
    assert_eq!(glob_code, 0, "stderr: {glob_err}");
    let global_skill = fake_home.join(".pi/agent/skills/fes2/SKILL.md");
    assert_eq!(std::fs::read_to_string(&global_skill).unwrap(), content);

    // Conflicting --global + --dir fails cleanly with exit 2
    let (bad_code, _, _) = run_fes_env(
        &workspace,
        &[("HOME", fake_home.to_str().unwrap())],
        &[
            "skill",
            "install",
            "--target",
            "pi",
            "--global",
            "--dir",
            custom_dir.to_str().unwrap(),
        ],
    );
    assert_eq!(bad_code, 2);
}

#[test]
fn pi_skill_content_is_cli_first_without_mcp_bloat() {
    let tmp = TempDir::new().unwrap();
    let (code, _, err) = run_fes_env(tmp.path(), &[], &["skill", "install", "--target", "pi"]);
    assert_eq!(code, 0, "stderr: {err}");
    let content = std::fs::read_to_string(tmp.path().join(".pi/skills/fes2/SKILL.md")).unwrap();

    for required in [
        "fes orient",
        "fes query",
        "fes get",
        "fes patch",
        "fes lint",
        "fes meta",
        "fes kb",
        "LEASE_HELD",
        "`4`",
        "fes lint --json || true",
        "--exit-zero",
        "PROVISO_EXIT_ZERO=1",
        "--out",
        "--from-proviso",
        ".pi/skills/fes2/SKILL.md",
        "~/.pi/agent/skills/fes2/SKILL.md",
    ] {
        assert!(
            content.contains(required),
            "Pi SKILL.md missing required token '{required}'"
        );
    }
    let lower = content.to_ascii_lowercase();
    for forbidden in [
        "kb_orient",
        "kb_patch",
        "kb_query",
        "mcp-setup",
        "mcpservers",
        "fes2 mcp",
        "pyrite",
        "orient.py",
        "backlog.py",
        "python3",
    ] {
        assert!(
            !lower.contains(forbidden),
            "Pi SKILL.md must not include '{forbidden}'"
        );
    }
}

#[test]
fn root_package_json_and_skills_manifest_are_zero_dependency_and_in_sync() {
    let root = repo_root();
    let pkg_raw = std::fs::read_to_string(root.join("package.json")).unwrap();
    let pkg: Value = serde_json::from_str(&pkg_raw).unwrap();

    for dep_key in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        assert!(
            pkg.get(dep_key).is_none(),
            "package.json must have zero {dep_key}"
        );
    }
    let keywords = pkg["keywords"].as_array().unwrap();
    assert!(keywords.iter().any(|k| k == "pi-package"));
    assert_eq!(pkg["pi"]["skills"], serde_json::json!(["./skills"]));

    let repo_skill = std::fs::read_to_string(root.join("skills/fes2/SKILL.md")).unwrap();
    let tmp = TempDir::new().unwrap();
    let (code, _, err) = run_fes_env(tmp.path(), &[], &["skill", "install", "--target", "pi"]);
    assert_eq!(code, 0, "stderr: {err}");
    let installed_skill =
        std::fs::read_to_string(tmp.path().join(".pi/skills/fes2/SKILL.md")).unwrap();
    assert_eq!(
        repo_skill, installed_skill,
        "skills/fes2/SKILL.md drifted from setup_skill.rs Pi template"
    );
}

fn setup_audit_kb(tmp: &Path) -> (PathBuf, PathBuf) {
    let kb_dir = tmp.join("research");
    let cache_dir = tmp.join("cache");
    std::fs::create_dir_all(kb_dir.join("assets")).unwrap();
    std::fs::write(kb_dir.join("assets/chart.png"), b"png").unwrap();
    let env_base = [("FES2_CACHE_DIR", cache_dir.to_str().unwrap())];

    let (c, _, e) = run_fes_env(
        tmp,
        &env_base,
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "res",
            "--template",
            "research",
        ],
    );
    assert_eq!(c, 0, "init stderr: {e}");

    let (c2, _, e2) = run_fes_env(
        &kb_dir,
        &env_base,
        &[
            "create",
            "-t",
            "ticket",
            "--id",
            "t-audit",
            "--title",
            "Audit Ticket",
            "-f",
            "status=open",
            "--body",
            "Valid chart: ![[assets/chart.png]]\n",
        ],
    );
    assert_eq!(c2, 0, "create stderr: {e2}");
    (kb_dir, cache_dir)
}

#[test]
fn cli_exit_code_audit_for_pi_bash_tool() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_audit_kb(tmp.path());
    let env_base = [("FES2_CACHE_DIR", cache_dir.to_str().unwrap())];

    for args in [
        &["orient"][..],
        &["schema"][..],
        &["health"][..],
        &["query", "Audit"][..],
        &["query", "definitely-zero-hits-xyz"][..],
        &["get", "t-audit"][..],
        &["tags"][..],
        &["queue", "ready"][..],
        &["queue", "board"][..],
        &["meta", "list", "t-audit"][..],
        &["lint"][..],
    ] {
        let (code, _, stderr) = run_fes_env(&kb_dir, &env_base, args);
        assert_eq!(code, 0, "command {args:?} exited {code} (stderr: {stderr})");
    }

    // Lease race -> exit 4 (LEASE_HELD)
    let (c1, _, e1) = run_fes_env(
        &kb_dir,
        &env_base,
        &["orient", "t-audit", "--claim", "worker-a", "--ttl", "600"],
    );
    assert_eq!(c1, 0, "claim A stderr: {e1}");
    let (c2, _, e2) = run_fes_env(
        &kb_dir,
        &env_base,
        &["orient", "t-audit", "--claim", "worker-b", "--ttl", "600"],
    );
    assert_eq!(c2, 4, "expected LEASE_HELD exit 4, got {c2} (stderr: {e2})");
    assert!(e2.contains("LEASE_HELD"), "stderr: {e2}");

    // Warning-only lint (missing_asset) -> exit 0
    let (cw, _, ew) = run_fes_env(
        &kb_dir,
        &env_base,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n-warn",
            "--title",
            "Missing Asset Only",
            "--body",
            "Draft asset: ![[assets/not-yet.png]]\n",
        ],
    );
    assert_eq!(cw, 0, "create warn note stderr: {ew}");
    let (lw_code, lw_out, _) = run_fes_env(&kb_dir, &env_base, &["lint", "--json"]);
    assert_eq!(lw_code, 0, "warning-only lint must exit 0");
    let lw_json: Value = serde_json::from_str(&lw_out).unwrap();
    assert_eq!(lw_json["error_count"], 0);
    assert_eq!(lw_json["warning_count"], 1);

    // Real broken wikilink -> exit 5
    let (cb, _, eb) = run_fes_env(
        &kb_dir,
        &env_base,
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n-broken",
            "--title",
            "Broken Link",
            "--body",
            "Broken: [[no-such-entry]]\n",
        ],
    );
    assert_eq!(cb, 0, "create broken note stderr: {eb}");
    let (lb_code, lb_out, _) = run_fes_env(&kb_dir, &env_base, &["lint", "--json"]);
    assert_eq!(lb_code, 5, "broken_link lint must exit 5");
    let lb_json: Value = serde_json::from_str(&lb_out).unwrap();
    assert_eq!(lb_json["error_count"], 1);
}

#[test]
fn config_toml_read_only_mount_blocks_cli_mutations() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache_dir) = setup_audit_kb(tmp.path());
    let cfg_path = tmp.path().join("config.toml");
    let scratch_dir = tmp.path().join("scratch");
    std::fs::create_dir_all(&scratch_dir).unwrap();
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"ro-lib\"\n[libraries.ro-lib]\nres = {{ path = \"{}\", read_only = true }}\n",
            kb_dir.display()
        ),
    )
    .unwrap();
    let cfg_env = [
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
    ];

    let (ro_get_code, _, ro_get_err) =
        run_fes_env(&scratch_dir, &cfg_env, &["get", "t-audit", "-k", "res"]);
    assert_eq!(ro_get_code, 0, "read failed: {ro_get_err}");

    let (ro_wr_code, _, ro_wr_err) = run_fes_env(
        &scratch_dir,
        &cfg_env,
        &[
            "create",
            "-k",
            "res",
            "-t",
            "note",
            "--title",
            "Blocked Write",
        ],
    );
    assert_eq!(ro_wr_code, 1, "write on read_only mount must exit 1");
    assert!(
        ro_wr_err.contains("PERMISSION_DENIED"),
        "expected PERMISSION_DENIED, got: {ro_wr_err}"
    );
}
