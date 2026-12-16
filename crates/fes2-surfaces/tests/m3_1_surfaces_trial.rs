#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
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

#[test]
fn cli_migrate_pin_ids_and_editorial_workflow_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("raw-kb");
    let pinned_out = tmp.path().join("pinned-kb");
    std::fs::create_dir_all(src.join("drafts")).unwrap();
    std::fs::write(
        src.join("drafts/story.md"),
        "---\ntitle: Municipal Budget Story\ntype: draft\n---\n\nLead paragraph.\n",
    )
    .unwrap();

    // Text preview prints unified diff
    let (dry_code, dry_txt, dry_err) = run_fes_env(
        tmp.path(),
        &[],
        &[
            "migrate",
            src.to_str().unwrap(),
            "--pin-ids",
            "--dry-run",
            "--format",
            "text",
        ],
    );
    assert_eq!(dry_code, 0, "stderr: {dry_err}");
    assert!(dry_txt.contains("pin_ids=true"), "text: {dry_txt}");
    assert!(dry_txt.contains("+id: story"), "diff missing: {dry_txt}");

    // JSON --out captures diffs=empty and counts
    let (out_code, out_json_s, out_err) = run_fes_env(
        tmp.path(),
        &[],
        &[
            "migrate",
            src.to_str().unwrap(),
            "--pin-ids",
            "--out",
            pinned_out.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(out_code, 0, "stderr: {out_err}");
    let out_json: Value = serde_json::from_str(&out_json_s).unwrap();
    assert_eq!(out_json["pin_ids"], true);
    assert_eq!(out_json["ids_pinned"], 1);
    assert_eq!(out_json["ids_preserved"], 0);
}

#[test]
fn cli_editorial_init_pass_log_and_orient_work_end_to_end() {
    let tmp = TempDir::new().unwrap();
    let ed_kb = tmp.path().join("ed-kb");
    let cache_dir = tmp.path().join("cache");
    let cache_s = cache_dir.to_str().unwrap();
    let envs = [("FES2_CACHE_DIR", cache_s)];
    assert_eq!(
        run_fes_env(
            tmp.path(),
            &envs,
            &["init", ed_kb.to_str().unwrap(), "--template", "editorial"]
        )
        .0,
        0
    );

    let (cr_code, _, cr_err) = run_fes_env(
        &ed_kb,
        &envs,
        &[
            "create",
            "-t",
            "draft",
            "--id",
            "city-audit",
            "--title",
            "City Audit Draft",
            "--body",
            "## Lead\n\nAudit findings. ^b1",
        ],
    );
    assert_eq!(cr_code, 0, "stderr: {cr_err}");

    let (log_code, _, log_err) = run_fes_env(
        &ed_kb,
        &envs,
        &[
            "meta",
            "log",
            "city-audit",
            "--kind",
            "pass-log",
            "--verdict",
            "revised",
            "--note",
            "Tightened lead and verified figures",
        ],
    );
    assert_eq!(log_code, 0, "stderr: {log_err}");

    let (list_code, list_out, list_err) = run_fes_env(
        &ed_kb,
        &envs,
        &["meta", "list", "city-audit", "--kind", "pass-log", "--json"],
    );
    assert_eq!(list_code, 0, "stderr: {list_err}");
    let list_json: Value = serde_json::from_str(&list_out).unwrap();
    assert_eq!(list_json["records"].as_array().unwrap().len(), 1);
    assert_eq!(list_json["records"][0]["record"]["verdict"], "revised");

    let (or_code, or_txt, or_err) = run_fes_env(
        &ed_kb,
        &envs,
        &[
            "orient",
            "editorial-reviser",
            "city-audit",
            "--format",
            "text",
        ],
    );
    assert_eq!(or_code, 0, "stderr: {or_err}");
    assert!(
        or_txt.contains("meta_tail (1)") && or_txt.contains("verdict=revised"),
        "orient text: {or_txt}"
    );
}

#[test]
fn cli_skill_install_all_targets_and_mcp_setup_have_zero_legacy_refs() {
    let tmp = TempDir::new().unwrap();
    let workspace = tmp.path().join("ws");
    std::fs::create_dir_all(&workspace).unwrap();

    let expected_paths = [
        ("claude", ".claude/skills/fes2/SKILL.md"),
        ("codex", ".agents/skills/fes2/SKILL.md"),
        ("cursor", ".cursor/rules/fes2.mdc"),
        ("antigravity", ".gemini/skills/fes2/SKILL.md"),
    ];
    for (target, rel) in expected_paths {
        let (code, _, err) =
            run_fes_env(&workspace, &[], &["skill", "install", "--target", target]);
        assert_eq!(code, 0, "target={target} err={err}");
        let content = std::fs::read_to_string(workspace.join(rel)).unwrap();
        for required in [
            "fes orient",
            "research-worker",
            "editorial-reviser",
            "editorial-fact-checker",
            "pass-log",
            "--pin-ids",
            "--source-tier",
            "fes commit",
            "orient_profiles",
            "budget_words",
            "claimable",
            "state_machine",
        ] {
            assert!(
                content.contains(required),
                "target={target} missing '{required}'"
            );
        }
        let lower = content.to_ascii_lowercase();
        for legacy in ["pyrite", "orient.py", "backlog.py", "python3"] {
            assert!(
                !lower.contains(legacy),
                "target={target} leaked legacy ref '{legacy}'"
            );
        }
    }

    // mcp-setup --command fes --no-cwd
    let (mcp_code, mcp_out, mcp_err) = run_fes_env(
        &workspace,
        &[],
        &[
            "mcp-setup",
            "--command",
            "fes",
            "--no-cwd",
            "--format",
            "json",
        ],
    );
    assert_eq!(mcp_code, 0, "stderr: {mcp_err}");
    let mcp_json: Value = serde_json::from_str(&mcp_out).unwrap();
    assert_eq!(mcp_json["mcpServers"]["fes2"]["command"], "fes");
    assert_eq!(
        mcp_json["mcpServers"]["fes2"]["args"],
        serde_json::json!(["mcp"])
    );
}

#[test]
fn cli_shadow_trial_smoke_via_fes2_config_and_fes2_library() {
    let tmp = TempDir::new().unwrap();
    let res_dir = tmp.path().join("shadow/research");
    let drf_dir = tmp.path().join("shadow/drafts");
    let cache_dir = tmp.path().join("cache");
    let scratch_cwd = tmp.path().join("random-dir");
    std::fs::create_dir_all(&scratch_cwd).unwrap();

    assert_eq!(
        run_fes_env(
            tmp.path(),
            &[],
            &["init", res_dir.to_str().unwrap(), "--template", "research"]
        )
        .0,
        0
    );
    assert_eq!(
        run_fes_env(
            tmp.path(),
            &[],
            &["init", drf_dir.to_str().unwrap(), "--template", "editorial"]
        )
        .0,
        0
    );

    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        "default_library = \"trial\"\n\n[libraries.trial]\nresearch = \"~/shadow/research\"\ndrafts = \"~/shadow/drafts\"\n\n[libraries.shadow]\nresearch = \"~/shadow/research\"\ndrafts = \"~/shadow/drafts\"\n",
    )
    .unwrap();

    let home_s = tmp.path().to_str().unwrap();
    let cfg_s = cfg_path.to_str().unwrap();
    let cache_s = cache_dir.to_str().unwrap();

    // 1. default_library + ~/ path expansion (without FES2_LIBRARY)
    let (d_code, d_out, d_err) = run_fes_env(
        &scratch_cwd,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", cfg_s),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_eq!(d_code, 0, "stderr: {d_err}");
    let d_json: Value = serde_json::from_str(&d_out).unwrap();
    assert_eq!(d_json["library"], "trial");

    // 2. FES2_LIBRARY explicit selection + lint
    let envs = [
        ("HOME", home_s),
        ("FES2_CONFIG", cfg_s),
        ("FES2_LIBRARY", "shadow"),
        ("FES2_CACHE_DIR", cache_s),
    ];
    let (h_code, h_out, h_err) = run_fes_env(&scratch_cwd, &envs, &["health", "--json"]);
    assert_eq!(h_code, 0, "stderr: {h_err}");
    assert_eq!(
        serde_json::from_str::<Value>(&h_out).unwrap()["library"],
        "shadow"
    );

    let (l_code, l_out, l_err) = run_fes_env(&scratch_cwd, &envs, &["lint", "--json"]);
    assert_eq!(l_code, 0, "stderr: {l_err}");
    assert_eq!(
        serde_json::from_str::<Value>(&l_out).unwrap()["error_count"],
        0
    );

    // 3. Unknown FES2_LIBRARY fails with KB_NOT_FOUND
    let (u_code, _, u_err) = run_fes_env(
        &scratch_cwd,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", cfg_s),
            ("FES2_LIBRARY", "unknown"),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_ne!(u_code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&u_err).unwrap()["error"]["code"],
        "KB_NOT_FOUND"
    );

    // 4. Malformed FES2_CONFIG fails loudly with SCHEMA_MISMATCH
    let bad_cfg = tmp.path().join("bad-config.toml");
    std::fs::write(&bad_cfg, "not valid = [ toml").unwrap();
    let (b_code, _, b_err) = run_fes_env(
        &scratch_cwd,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", bad_cfg.to_str().unwrap()),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_ne!(b_code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&b_err).unwrap()["error"]["code"],
        "SCHEMA_MISMATCH"
    );
}

#[test]
fn cli_migrate_pin_ids_preserves_bom_crlf_and_second_run_is_idempotent() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("bom-cli-src");
    let out = tmp.path().join("bom-cli-out");
    std::fs::create_dir_all(src.join("notes")).unwrap();

    std::fs::write(
        src.join("notes/null-bom.md"),
        b"\xEF\xBB\xBF---\r\nid: null\r\ntitle: Null BOM\r\ntype: note\r\n---\r\n\r\nCRLF body.\r\n",
    )
    .unwrap();
    std::fs::write(
        src.join("notes/plain-bom.md"),
        b"\xEF\xBB\xBF# Plain BOM\r\n\r\nNo frontmatter.\r\n",
    )
    .unwrap();

    let (code1, out1_s, err1) = run_fes_env(
        tmp.path(),
        &[],
        &[
            "migrate",
            src.to_str().unwrap(),
            "--pin-ids",
            "--out",
            out.to_str().unwrap(),
            "--format",
            "json",
        ],
    );
    assert_eq!(code1, 0, "stderr: {err1}");
    let json1: Value = serde_json::from_str(&out1_s).unwrap();
    assert_eq!(json1["pin_ids"], true);
    assert_eq!(json1["ids_pinned"], 2);
    assert_eq!(json1["ids_preserved"], 0);

    for (rel, expected_id) in [
        ("notes/null-bom.md", "null-bom"),
        ("notes/plain-bom.md", "plain-bom"),
    ] {
        let raw = std::fs::read(out.join(rel)).unwrap();
        assert!(raw.starts_with(&[0xEF, 0xBB, 0xBF]), "{rel} missing BOM");
        let text = std::str::from_utf8(&raw[3..]).unwrap();
        assert!(text.contains(&format!("id: {expected_id}\r\n")));
        assert!(!text.replace("\r\n", "").contains('\n'));
    }

    let (code2, out2_s, err2) = run_fes_env(
        tmp.path(),
        &[],
        &[
            "migrate",
            out.to_str().unwrap(),
            "--pin-ids",
            "--dry-run",
            "--format",
            "json",
        ],
    );
    assert_eq!(code2, 0, "stderr: {err2}");
    let json2: Value = serde_json::from_str(&out2_s).unwrap();
    assert_eq!(json2["pin_ids"], true);
    assert_eq!(json2["ids_pinned"], 0);
    assert_eq!(json2["ids_preserved"], 2);
    assert_eq!(json2["entries_migrated"], 0);
    assert!(json2.get("diffs").is_none());
}

#[test]
fn cli_fes2_library_did_you_mean_and_trusted_library_tilde_expansion() {
    let tmp = TempDir::new().unwrap();
    let shared_kb = tmp.path().join("shared-kb");
    let ws = tmp.path().join("workspace");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&ws).unwrap();

    assert_eq!(
        run_fes_env(
            tmp.path(),
            &[],
            &["init", shared_kb.to_str().unwrap(), "--template", "notes"]
        )
        .0,
        0
    );
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ws-lib\"\n\n[kbs]\nshared = \"../shared-kb\"\n",
    )
    .unwrap();

    let home_s = tmp.path().to_str().unwrap();
    let cache_s = cache_dir.to_str().unwrap();
    let empty_cfg = tmp.path().join("empty-config.toml");
    std::fs::write(&empty_cfg, "").unwrap();

    let (untrusted_code, _, untrusted_err) = run_fes_env(
        &ws,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", empty_cfg.to_str().unwrap()),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_ne!(untrusted_code, 0);
    assert_eq!(
        serde_json::from_str::<Value>(&untrusted_err).unwrap()["error"]["code"],
        "LIBRARY_TRUST_VIOLATION"
    );

    let cfg_path = tmp.path().join("trusted-config.toml");
    std::fs::write(
        &cfg_path,
        "trusted_library_files = [\"~/workspace/.fes2-library.toml\"]\n\n[libraries.alpha]\nshared = \"~/shared-kb\"\n\n[libraries.beta]\nshared = \"~/shared-kb\"\n",
    )
    .unwrap();
    let cfg_s = cfg_path.to_str().unwrap();

    let (trusted_code, trusted_out, trusted_err) = run_fes_env(
        &ws,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", cfg_s),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_eq!(trusted_code, 0, "stderr: {trusted_err}");
    let trusted_json: Value = serde_json::from_str(&trusted_out).unwrap();
    assert_eq!(trusted_json["library"], "ws-lib");

    let (unknown_code, _, unknown_err) = run_fes_env(
        &ws,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", cfg_s),
            ("FES2_LIBRARY", "typo-lib"),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_ne!(unknown_code, 0);
    let err_json: Value = serde_json::from_str(&unknown_err).unwrap();
    assert_eq!(err_json["error"]["code"], "KB_NOT_FOUND");
    assert_eq!(
        err_json["error"]["did_you_mean"],
        serde_json::json!(["alpha", "beta"])
    );

    let missing_cfg = tmp.path().join("does-not-exist.toml");
    let (miss_code, _, miss_err) = run_fes_env(
        &ws,
        &[
            ("HOME", home_s),
            ("FES2_CONFIG", missing_cfg.to_str().unwrap()),
            ("FES2_CACHE_DIR", cache_s),
        ],
        &["health", "--json"],
    );
    assert_ne!(miss_code, 0);
    let miss_json: Value = serde_json::from_str(&miss_err).unwrap();
    assert_eq!(miss_json["error"]["code"], "KB_NOT_FOUND");
    assert!(miss_json["error"]["message"]
        .as_str()
        .unwrap()
        .contains("does-not-exist.toml"));
}
