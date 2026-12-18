#![allow(clippy::unwrap_used)]

use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes_with_env(
    cwd: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> TestResult<(i32, String, String)> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.current_dir(cwd)
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(args);
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

fn assert_guided_commands_succeed(
    cwd: &Path,
    env_vars: &[(&str, &str)],
    commands: &[Value],
) -> TestResult {
    assert_eq!(commands.len(), 3);

    let argv_for = |idx: usize| -> Vec<&str> {
        commands[idx]["argv"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|v| v.as_str().unwrap())
            .collect()
    };

    // Step 1: queue ready (task-1 ready, task-2 blocked)
    let (c1, o1, e1) = run_fes_with_env(cwd, env_vars, &argv_for(0))?;
    assert_eq!(c1, 0, "step 1 failed: {e1}");
    let v1: Value = serde_json::from_str(&o1)?;
    let ready_ids: Vec<&str> = v1["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(ready_ids, vec!["task-1"], "v1={v1}");

    // Step 2: orient dev task-1 --claim demo-agent --budget 400
    let (c2, o2, e2) = run_fes_with_env(cwd, env_vars, &argv_for(1))?;
    assert_eq!(c2, 0, "step 2 failed: {e2}");
    let v2: Value = serde_json::from_str(&o2)?;
    assert_eq!(v2["lease"]["worker_id"], "demo-agent", "v2={v2}");
    assert_eq!(v2["focal_entry"]["id"], "task-1", "v2={v2}");

    // Step 3: meta stale-diff adr-0001
    let (c3, o3, e3) = run_fes_with_env(cwd, env_vars, &argv_for(2))?;
    assert_eq!(c3, 0, "step 3 failed: {e3}");
    let v3: Value = serde_json::from_str(&o3)?;
    assert!(
        v3["stale_count"].as_u64().unwrap_or(0) >= 1,
        "expected stale anchor on adr-0001: {v3}"
    );
    let diff_str = v3.to_string();
    assert!(
        diff_str.contains("3.8ms") && diff_str.contains("4.4ms"),
        "expected prior/current diff values in {v3}"
    );
    Ok(())
}

#[test]
fn fes_demo_seeds_isolated_kb_and_all_guided_commands_succeed() -> TestResult {
    let tmp = TempDir::new()?;
    let scratch_tmp = tmp.path().join("tmpdir");
    let cache_dir = tmp.path().join("cache");
    let xdg_cfg = tmp.path().join("xdg_config");
    let custom_cfg = tmp.path().join("host-config.toml");
    let sentinel_cfg = "# sentinel host config\ndefault_library = \"host\"\n[libraries.host]\nnotes = \"/nonexistent/host-kb\"\n";
    std::fs::create_dir_all(&scratch_tmp)?;
    std::fs::create_dir_all(&xdg_cfg)?;
    std::fs::write(&custom_cfg, sentinel_cfg)?;

    let env_vars = [
        ("TMPDIR", scratch_tmp.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("XDG_CONFIG_HOME", xdg_cfg.to_str().unwrap()),
        ("FES2_CONFIG", custom_cfg.to_str().unwrap()),
        ("FES2_NO_DAEMON", "1"),
    ];

    // 1. Auto-created scratch dir with `--format text` prints guided walkthrough
    let (txt_code, txt_out, txt_err) =
        run_fes_with_env(tmp.path(), &env_vars, &["--format", "text", "demo"])?;
    assert_eq!(txt_code, 0, "demo text failed: {txt_err}");
    assert!(txt_out.contains("queue ready"), "{txt_out}");
    assert!(
        txt_out.contains("orient dev task-1 --claim demo-agent --budget 400"),
        "{txt_out}"
    );
    assert!(txt_out.contains("meta stale-diff adr-0001"), "{txt_out}");
    assert_eq!(std::fs::read_to_string(&custom_cfg)?, sentinel_cfg);
    assert_eq!(std::fs::read_dir(&xdg_cfg)?.count(), 0);

    // 2. Explicit `--dir` + `--json` returns structured JSON and runs all 3 guided commands
    let explicit_dir = tmp.path().join("my-demo-kb");
    let (json_code, json_out, json_err) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", explicit_dir.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(json_code, 0, "demo --json failed: {json_err}");
    let demo_json: Value = serde_json::from_str(&json_out)?;
    assert_eq!(demo_json["ok"], true);
    assert_eq!(demo_json["kb"], "demo");
    assert_eq!(demo_json["entries_created"], 4);
    assert_eq!(demo_json["ready_entry"], "task-1");
    assert_eq!(demo_json["blocked_entry"], "task-2");
    assert_eq!(demo_json["stale_entry"], "adr-0001");

    assert_guided_commands_succeed(
        tmp.path(),
        &env_vars,
        demo_json["commands"].as_array().unwrap(),
    )?;

    // Seeded KB passes `fes lint` with 0 errors
    let (lc, lo, le) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &[
            "-C",
            explicit_dir.to_str().unwrap(),
            "lint",
            "--summary",
            "--json",
        ],
    )?;
    assert_eq!(lc, 0, "demo lint failed: {le}");
    let lv: Value = serde_json::from_str(&lo)?;
    assert_eq!(lv["error_count"], 0, "lv={lv}");

    // Re-running demo into an existing KB directory fails closed with DUPLICATE_ID
    let (dup_code, _, dup_err) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", explicit_dir.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(dup_code, 1, "expected exit 1 on duplicate demo dir");
    assert!(dup_err.contains("DUPLICATE_ID"), "stderr={dup_err}");

    assert_eq!(std::fs::read_to_string(&custom_cfg)?, sentinel_cfg);
    assert_eq!(std::fs::read_dir(&xdg_cfg)?.count(), 0);
    Ok(())
}

#[test]
fn cli_help_guides_and_migrate_hints_match_current_flags_and_repo_context() -> TestResult {
    let tmp = TempDir::new()?;
    let (q_code, q_out, q_err) = run_fes_with_env(tmp.path(), &[], &["guide", "queues"])?;
    assert_eq!(q_code, 0, "stderr={q_err}");
    assert!(
        q_out.contains("<to_status>") && q_out.contains("--to <state>"),
        "guide queues missing positional + --to forms:\n{q_out}"
    );

    let (s_code, s_out, s_err) = run_fes_with_env(tmp.path(), &[], &["guide", "schema"])?;
    assert_eq!(s_code, 0, "stderr={s_err}");
    assert!(
        s_out.contains("version: 1") && s_out.contains("fes init"),
        "guide schema missing version 1/2 clarity:\n{s_out}"
    );

    let (m_code, m_out, m_err) = run_fes_with_env(tmp.path(), &[], &["migrate", "--help"])?;
    assert_eq!(m_code, 0, "stderr={m_err}");
    assert!(
        m_out.contains("FeS2 source repository") && m_out.contains("scripts/fes2-legacy-tools.py"),
        "migrate --help missing source-repo clarification:\n{m_out}"
    );
    Ok(())
}
