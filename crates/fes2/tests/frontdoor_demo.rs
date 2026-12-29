#![allow(clippy::unwrap_used)]

use crate::common;

use common::isolated_command;
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use tempfile::TempDir;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn run_fes_raw_env(
    cwd: &Path,
    remove_library: bool,
    envs: &[(&str, &str)],
    args: &[&str],
) -> TestResult<(i32, String, String)> {
    let mut cmd = isolated_command(env!("CARGO_BIN_EXE_fes"));
    cmd.current_dir(cwd)
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_DAEMON_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .args(args);
    if remove_library {
        cmd.env_remove("FES2_LIBRARY");
    }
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

fn run_fes_with_env(
    cwd: &Path,
    envs: &[(&str, &str)],
    args: &[&str],
) -> TestResult<(i32, String, String)> {
    run_fes_raw_env(cwd, true, envs, args)
}

fn assert_guided_commands_succeed(
    cwd: &Path,
    env_vars: &[(&str, &str)],
    commands: &[Value],
) -> TestResult {
    assert_eq!(commands.len(), 6);
    let subcommands: Vec<&str> = commands
        .iter()
        .map(|c| c["argv"][3].as_str().unwrap())
        .collect();
    assert_eq!(
        subcommands,
        vec!["status", "query", "queue", "orient", "meta", "edit"]
    );
    let argv_for = |idx: usize| -> Vec<&str> {
        commands[idx]["argv"]
            .as_array()
            .unwrap()
            .iter()
            .skip(1)
            .map(|v| v.as_str().unwrap())
            .collect()
    };
    // `fes edit` opens $EDITOR; use a cross-platform no-op editor so the step runs non-interactively.
    #[cfg(windows)]
    let noop_editor = "cmd /C rem";
    #[cfg(not(windows))]
    let noop_editor = "true";
    let mut env_vars = env_vars.to_vec();
    env_vars.push(("EDITOR", noop_editor));
    env_vars.push(("VISUAL", noop_editor));
    let env_vars = env_vars.as_slice();

    let (c0, o0, e0) = run_fes_with_env(cwd, env_vars, &argv_for(0))?;
    assert_eq!(c0, 0, "status step failed: {e0}");
    let v0: Value = serde_json::from_str(&o0)?;
    assert_eq!(v0["total_entries"], 4, "v0={v0}");

    let (cq, oq, eq) = run_fes_with_env(cwd, env_vars, &argv_for(1))?;
    assert_eq!(cq, 0, "query step failed: {eq}");
    assert!(
        oq.contains("adr-0001"),
        "query should surface the ADR: {oq}"
    );

    let (c1, o1, e1) = run_fes_with_env(cwd, env_vars, &argv_for(2))?;
    assert_eq!(c1, 0, "step 1 failed: {e1}");
    let v1: Value = serde_json::from_str(&o1)?;
    let ready_ids: Vec<&str> = v1["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["id"].as_str())
        .collect();
    assert_eq!(ready_ids, vec!["task-1"], "v1={v1}");

    let (c2, o2, e2) = run_fes_with_env(cwd, env_vars, &argv_for(3))?;
    assert_eq!(c2, 0, "step 2 failed: {e2}");
    let v2: Value = serde_json::from_str(&o2)?;
    assert_eq!(v2["lease"]["worker_id"], "demo-agent", "v2={v2}");
    assert_eq!(v2["focal_entry"]["id"], "task-1", "v2={v2}");

    let (c3, o3, e3) = run_fes_with_env(cwd, env_vars, &argv_for(4))?;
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

    let (c5, o5, e5) = run_fes_with_env(cwd, env_vars, &argv_for(5))?;
    assert_eq!(c5, 0, "edit step failed: {e5}");
    let v5: Value = serde_json::from_str(&o5)?;
    assert_eq!(v5["id"], "task-1", "v5={v5}");
    assert_eq!(v5["changed"], false, "v5={v5}");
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

    let (txt_code, txt_out, txt_err) =
        run_fes_with_env(tmp.path(), &env_vars, &["--format", "text", "demo"])?;
    assert_eq!(txt_code, 0, "demo text failed: {txt_err}");
    assert!(txt_out.contains(" status"), "{txt_out}");
    assert!(txt_out.contains(" query blake3"), "{txt_out}");
    assert!(txt_out.contains(" edit task-1"), "{txt_out}");
    assert!(txt_out.contains("queue ready"), "{txt_out}");
    assert!(
        txt_out.contains("orient dev task-1 --claim demo-agent --budget 400"),
        "{txt_out}"
    );
    assert!(txt_out.contains("meta stale-diff adr-0001"), "{txt_out}");
    assert_eq!(std::fs::read_to_string(&custom_cfg)?, sentinel_cfg);
    assert_eq!(std::fs::read_dir(&xdg_cfg)?.count(), 0);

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
fn fes_demo_ignores_fes2_library_and_corrupt_fes2_config() -> TestResult {
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    let prod_kb = tmp.path().join("prod-kb");
    let cfg_path = tmp.path().join("config.toml");

    let base_env = [
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_NO_DAEMON", "1"),
    ];
    let (ic, _, ie) = run_fes_with_env(
        tmp.path(),
        &base_env,
        &["init", prod_kb.to_str().unwrap(), "--template", "software"],
    )?;
    assert_eq!(ic, 0, "prod init failed: {ie}");
    std::fs::write(
        &cfg_path,
        format!(
            "[libraries.prod]\nprod = \"{}\"\n",
            prod_kb.to_string_lossy().replace('\\', "\\\\")
        ),
    )?;

    let demo_dir = tmp.path().join("isolated-demo");
    let lib_env = [
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_CONFIG", cfg_path.to_str().unwrap()),
        ("FES2_LIBRARY", "prod"),
        ("FES2_NO_DAEMON", "1"),
    ];
    let (dc, dout, derr) = run_fes_raw_env(
        tmp.path(),
        false,
        &lib_env,
        &[
            "--format",
            "text",
            "demo",
            "--dir",
            demo_dir.to_str().unwrap(),
        ],
    )?;
    assert_eq!(dc, 0, "demo with FES2_LIBRARY failed: {derr}");
    assert!(dout.contains("FES2_LIBRARY= "), "{dout}");
    assert!(demo_dir.join("backlog/task-1.md").is_file());
    assert!(!prod_kb.join("backlog/task-1.md").exists());
    assert!(!prod_kb.join("adrs").exists());

    // Corrupt FES2_CONFIG must not break `fes demo` or be overwritten
    let bad_cfg = tmp.path().join("corrupt-config.toml");
    let bad_raw = "not = [valid == toml";
    std::fs::write(&bad_cfg, bad_raw)?;
    let demo_dir2 = tmp.path().join("isolated-demo-2");
    let bad_env = [
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_CONFIG", bad_cfg.to_str().unwrap()),
        ("FES2_NO_DAEMON", "1"),
    ];
    let (bc, _, berr) = run_fes_with_env(
        tmp.path(),
        &bad_env,
        &["demo", "--dir", demo_dir2.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(bc, 0, "demo with corrupt FES2_CONFIG failed: {berr}");
    assert!(demo_dir2.join("backlog/task-1.md").is_file());
    assert_eq!(std::fs::read_to_string(&bad_cfg)?, bad_raw);
    Ok(())
}

#[cfg(unix)]
#[test]
fn fes_demo_refuses_nonempty_dir_symlinks_and_files_safely() -> TestResult {
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    let env_vars = [
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_NO_DAEMON", "1"),
    ];

    // 1. Existing non-empty directory -> refused (CONFLICT), files & .gitignore untouched
    let nonempty = tmp.path().join("nonempty");
    std::fs::create_dir_all(&nonempty)?;
    std::fs::write(nonempty.join(".gitignore"), "custom-ignore\n")?;
    std::fs::write(nonempty.join("notes.md"), "# User Note\n")?;
    let (ne_code, _, ne_err) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", nonempty.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(ne_code, 1, "expected exit 1 on non-empty dir: {ne_err}");
    assert!(ne_err.contains("CONFLICT"), "stderr={ne_err}");
    assert!(!nonempty.join("kb.yaml").exists());
    assert_eq!(
        std::fs::read_to_string(nonempty.join(".gitignore"))?,
        "custom-ignore\n"
    );

    // 2. Existing empty directory -> allowed
    let empty_dir = tmp.path().join("empty");
    std::fs::create_dir_all(&empty_dir)?;
    let (em_code, _, em_err) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", empty_dir.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(em_code, 0, "empty dir failed: {em_err}");
    assert!(empty_dir.join("kb.yaml").is_file());

    // 3. Leaf symlink & intermediate relative symlink traversal -> refused (exit 2)
    let real_target = tmp.path().join("real-target");
    std::fs::create_dir_all(&real_target)?;
    let link_path = tmp.path().join("link-dir");
    std::os::unix::fs::symlink(&real_target, &link_path)?;
    for rel_arg in ["link-dir", "link-dir/nested"] {
        let (sc, _, serr) =
            run_fes_with_env(tmp.path(), &env_vars, &["demo", "--dir", rel_arg, "--json"])?;
        assert_eq!(sc, 2, "expected exit 2 for '{rel_arg}': {serr}");
        assert!(serr.contains("INVALID_ARGUMENT"), "stderr={serr}");
    }
    assert_eq!(std::fs::read_dir(&real_target)?.count(), 0);

    // 4. Regular file target -> refused (exit 2)
    let reg_file = tmp.path().join("file.txt");
    std::fs::write(&reg_file, "hello")?;
    let (fc, _, ferr) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", reg_file.to_str().unwrap(), "--json"],
    )?;
    assert_eq!(fc, 2, "expected exit 2 for file target: {ferr}");
    assert!(ferr.contains("INVALID_ARGUMENT"), "stderr={ferr}");
    Ok(())
}

#[test]
fn fes_demo_formats_spaces_and_unique_scratch_dirs() -> TestResult {
    let tmp = TempDir::new()?;
    let scratch_tmp = tmp.path().join("tmpdir");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&scratch_tmp)?;
    let env_vars = [
        ("TMPDIR", scratch_tmp.to_str().unwrap()),
        ("FES2_CACHE_DIR", cache_dir.to_str().unwrap()),
        ("FES2_NO_DAEMON", "1"),
    ];

    // Repeated no-`--dir` runs allocate distinct scratch directories
    let (c_a, out_a, err_a) = run_fes_with_env(tmp.path(), &env_vars, &["demo", "--ids"])?;
    assert_eq!(c_a, 0, "demo A failed: {err_a}");
    let (c_b, out_b, err_b) = run_fes_with_env(tmp.path(), &env_vars, &["demo", "--ids"])?;
    assert_eq!(c_b, 0, "demo B failed: {err_b}");
    assert_ne!(out_a.trim(), out_b.trim());

    // `--dir` with spaces quotes cleanly in shell commands & all output formats render cleanly
    let spaced = tmp.path().join("my demo kb");
    let (jc, jout, jerr) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &["demo", "--dir", spaced.to_str().unwrap(), "--jsonl"],
    )?;
    assert_eq!(jc, 0, "jsonl failed: {jerr}");
    let jv: Value = serde_json::from_str(jout.trim())?;
    assert!(
        jv["commands"][0]["command"].as_str().unwrap().contains("'"),
        "expected quoted spaced path: {jv}"
    );
    assert_guided_commands_succeed(tmp.path(), &env_vars, jv["commands"].as_array().unwrap())?;

    let spaced_yaml = tmp.path().join("yaml demo");
    let (yc, yout, yerr) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &[
            "demo",
            "--dir",
            spaced_yaml.to_str().unwrap(),
            "--format",
            "yaml",
        ],
    )?;
    assert_eq!(yc, 0, "yaml failed: {yerr}");
    assert!(!yout.ends_with("\n\n"), "double trailing newline: {yout:?}");
    let yv: Value = fes2_model::yaml::from_str(&yout)?;
    assert_eq!(yv["kb"], Value::String("demo".to_owned()));

    let spaced_md = tmp.path().join("md demo");
    let (mc, mout, merr) = run_fes_with_env(
        tmp.path(),
        &env_vars,
        &[
            "demo",
            "--dir",
            spaced_md.to_str().unwrap(),
            "--format",
            "markdown",
        ],
    )?;
    assert_eq!(mc, 0, "markdown failed: {merr}");
    assert!(mout.contains("## FeS2 Demo KB") && mout.contains("```bash"));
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
