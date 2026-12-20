#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::TestCache;
use fes2_model::{ErrorCode, FesError};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::render::render_error;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes_isolated(
    cache: &TestCache,
    cwd: &Path,
    extra_env: &[(&str, &str)],
    args: &[&str],
) -> (i32, String, String) {
    let mut cmd = cache.fes_command(env!("CARGO_BIN_EXE_fes"), cwd);
    cmd.env("XDG_CONFIG_HOME", cache.state_path().join("xdg"))
        .env("HOME", cache.state_path().join("home"))
        .env_remove("FES2_AUTH_TOKEN")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn create_sample_kb(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir.join("notes")).unwrap();
    std::fs::write(
        dir.join("kb.yaml"),
        format!(
            "version: 2\nname: {name}\ntypes:\n  note:\n    fields:\n      topic: {{ type: string }}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("notes/n-1.md"),
        "---\nid: n-1\ntype: note\ntitle: Dotenv Immunity Note\n---\nVerified clean body.\n",
    )
    .unwrap();
}

#[test]
fn ambient_dotenv_files_in_pwd_and_kb_root_are_completely_ignored() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb-root");
    let sub_pwd = kb_dir.join("notes");
    create_sample_kb(&kb_dir, "notes");

    let evil_cache = tmp.path().join("evil-cache");
    let evil_cfg = tmp.path().join("evil.toml");
    let dotenv_payload = format!(
        "FES2_LIBRARY=evil\nFES2_CONFIG={}\nFES2_CACHE_DIR={}\nFES2_AUTH_TOKEN=leaked\nFES2_FORMAT=yaml\n",
        evil_cfg.display(),
        evil_cache.display()
    );
    std::fs::write(kb_dir.join(".env"), &dotenv_payload).unwrap();
    std::fs::write(sub_pwd.join(".env"), &dotenv_payload).unwrap();

    let run_in_pwd = |args: &[&str]| -> (i32, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_fes"))
            .current_dir(&sub_pwd)
            .args(args)
            .env("FES2_CACHE_DIR", cache.path())
            .env("FES2_STATE_DIR", cache.state_path())
            .env("FES2_NO_DAEMON", "1")
            .env("XDG_CONFIG_HOME", cache.state_path().join("xdg"))
            .env("HOME", cache.state_path().join("home"))
            .env_remove("FES2_CONFIG")
            .env_remove("FES2_LIBRARY")
            .env_remove("FES2_FORMAT")
            .env_remove("FES2_AUTH_TOKEN")
            .env_remove("FES2_DAEMON_SOCKET")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    let (qc, q_out, q_err) = run_in_pwd(&["query", "Dotenv", "--format", "text"]);
    assert_eq!(qc, 0, "query stderr: {q_err}");
    assert!(q_out.contains("n-1"), "query stdout: {q_out}");
    assert!(
        !q_out.trim_start().starts_with('{'),
        "must stay text: {q_out}"
    );

    let (gc, g_out, g_err) = run_in_pwd(&["get", "n-1", "--format", "text"]);
    assert_eq!(gc, 0, "get stderr: {g_err}");
    assert!(
        g_out.contains("Verified clean body."),
        "get stdout: {g_out}"
    );

    let (lc, _l_out, l_err) = run_in_pwd(&["lint", "--format", "text"]);
    assert_eq!(lc, 0, "lint stderr: {l_err}");

    let (wc, w_out, w_err) = run_in_pwd(&["library", "which", "--format", "json"]);
    assert_eq!(wc, 0, "library which stderr: {w_err}");
    let w_json: Value = serde_json::from_str(&w_out).unwrap();
    assert_eq!(w_json["source_kind"], "kb_yaml_standalone");
    assert_eq!(w_json["library_name"], "local-notes");
    assert!(
        !evil_cache.exists(),
        "evil cache dir from .env must not be created"
    );

    let (vc, v_out, v_err) = run_in_pwd(&["version", "--format", "text"]);
    assert_eq!(vc, 0, "version stderr: {v_err}");
    assert!(
        !v_out.trim_start().starts_with('{'),
        "version must respect --format text"
    );

    // Without `--format` on piped stdout, default format is JSON (must NOT switch to YAML from `.env`)
    let (def_qc, def_q_out, def_q_err) = run_in_pwd(&["query", "Dotenv"]);
    assert_eq!(def_qc, 0, "default query stderr: {def_q_err}");
    let def_q_json: Value = serde_json::from_str(&def_q_out)
        .expect("piped default query must stay JSON, not YAML from .env");
    assert_eq!(def_q_json["hits"][0]["id"], "n-1");

    let (def_wc, def_w_out, def_w_err) = run_in_pwd(&["library", "which"]);
    assert_eq!(def_wc, 0, "default library which stderr: {def_w_err}");
    let def_w_json: Value = serde_json::from_str(&def_w_out)
        .expect("piped default library which must stay JSON, not YAML from .env");
    assert_eq!(def_w_json["source_kind"], "kb_yaml_standalone");
}

fn setup_competing_library_fixture(tmp: &Path) -> (PathBuf, String) {
    let repo = tmp.join("repo");
    let kb_a = repo.join("alpha");
    let kb_b1 = repo.join("beta-local");
    let kb_b2 = repo.join("beta-prod");
    let kb_c = repo.join("gamma");
    let kb_d = repo.join("delta");
    for (d, n) in [
        (&kb_a, "alpha"),
        (&kb_b1, "beta"),
        (&kb_b2, "beta"),
        (&kb_c, "gamma"),
        (&kb_d, "delta"),
    ] {
        create_sample_kb(d, n);
    }

    std::fs::write(
        repo.join(".fes2-library.toml"),
        "library = \"repo-lib\"\n[kbs]\nalpha = \"alpha\"\nbeta = { path = \"beta-local\", read_only = false }\ndelta = \"delta\"\n",
    )
    .unwrap();

    let cfg_path = tmp.join("user-config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"prod\"\n[libraries.prod]\nalpha = '{}'\nbeta = {{ path = '{}', read_only = true }}\ngamma = '{}'\n",
            kb_a.display(),
            kb_b2.display(),
            kb_c.display()
        ),
    )
    .unwrap();
    (repo, cfg_path.to_string_lossy().into_owned())
}

#[test]
fn cli_library_which_and_diff_render_text_markdown_and_json() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let (repo, cfg_s) = setup_competing_library_fixture(tmp.path());
    let env = [("FES2_CONFIG", cfg_s.as_str()), ("FES2_LIBRARY", "prod")];

    let (wc, w_json_s, w_err) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "which", "--format", "json"],
    );
    assert_eq!(wc, 0, "stderr: {w_err}");
    let w_json: Value = serde_json::from_str(&w_json_s).unwrap();
    assert_eq!(w_json["library_name"], "prod");
    assert_eq!(w_json["source_kind"], "fes2_library_env");
    assert!(w_json["shadowed_configs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["source_kind"] == "local_library_toml"));

    let (wtc, w_text, _) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "which", "--format", "text"],
    );
    assert_eq!(wtc, 0);
    assert!(w_text.contains("library: prod") && w_text.contains("shadowed_configs:"));

    let (wmc, w_md, _) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "which", "--format", "markdown"],
    );
    assert_eq!(wmc, 0);
    assert!(
        w_md.contains("## Active Library") && w_md.contains("### Shadowed / Competing Configs")
    );

    let (dc, d_json_s, d_err) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "diff", "--format", "json"],
    );
    assert_eq!(dc, 0, "stderr: {d_err}");
    let d_json: Value = serde_json::from_str(&d_json_s).unwrap();
    assert_eq!(d_json["has_drift"], true);
    assert_eq!(d_json["status"], "drift_detected");
    assert_eq!(d_json["drifted"][0]["kb"], "beta");
    assert_eq!(d_json["drifted"][0]["path_differs"], true);
    assert_eq!(d_json["drifted"][0]["read_only_differs"], true);

    let (dtc, d_text, _) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "diff", "--format", "text"],
    );
    assert_eq!(dtc, 0);
    assert!(d_text.contains("only in active: gamma") && d_text.contains("only in other: delta"));
    assert!(
        d_text.contains("drifted beta:") && d_text.contains("read_only active=true vs other=false")
    );

    let (dmc, d_md, _) = run_fes_isolated(
        &cache,
        &repo,
        &env,
        &["library", "diff", "--format", "markdown"],
    );
    assert_eq!(dmc, 0);
    assert!(d_md.contains("## Library Drift Diff") && d_md.contains("drifted (path+read_only)"));

    let (oc, o_json_s, o_err) = run_fes_isolated(
        &cache,
        &repo,
        &[],
        &["library", "diff", "--other", &cfg_s, "--format", "json"],
    );
    assert_eq!(oc, 0, "stderr: {o_err}");
    let o_json: Value = serde_json::from_str(&o_json_s).unwrap();
    assert_eq!(o_json["active_library"], "repo-lib");
    assert_eq!(o_json["other_library"], "prod");
    assert_eq!(o_json["has_drift"], true);
}

#[test]
fn cli_host_config_rewrite_protection_for_skill_and_kb_add() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    let (c1, _, e1) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &["skill", "install", "--target", "claude"],
    );
    assert_eq!(c1, 0, "stderr: {e1}");
    let skill_path = ws.join(".claude/skills/fes2/SKILL.md");
    std::fs::write(&skill_path, "# User-edited skill\n").unwrap();

    let (c_refuse, _, e_refuse) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &["skill", "install", "--target", "claude", "--format", "json"],
    );
    assert_eq!(c_refuse, 1);
    assert!(e_refuse.contains("CONFLICT") && e_refuse.contains("--force"));
    assert_eq!(
        std::fs::read_to_string(&skill_path).unwrap(),
        "# User-edited skill\n"
    );

    let (c_force, out_force, e_force) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &[
            "skill", "install", "--target", "claude", "--force", "--format", "text",
        ],
    );
    assert_eq!(c_force, 0, "stderr: {e_force}");
    assert!(out_force.contains("replaced:"), "stdout: {out_force}");
    assert!(std::fs::read_to_string(&skill_path)
        .unwrap()
        .contains("FeS2 Workflow"));

    let kb_dir = tmp.path().join("my-kb");
    create_sample_kb(&kb_dir, "mykb");
    let cfg_path = tmp.path().join("corrupt-config.toml");
    std::fs::write(&cfg_path, "not = [valid toml\n").unwrap();
    let cfg_s = cfg_path.to_string_lossy().into_owned();
    let kb_s = kb_dir.to_string_lossy().into_owned();

    let (kc_refuse, _, ke_refuse) = run_fes_isolated(
        &cache,
        &ws,
        &[("FES2_CONFIG", &cfg_s)],
        &["kb", "add", "mykb", &kb_s],
    );
    assert_eq!(kc_refuse, 1);
    assert!(ke_refuse.contains("refusing lossy rewrite"));

    let (kc_force, k_out_force, ke_force) = run_fes_isolated(
        &cache,
        &ws,
        &[("FES2_CONFIG", &cfg_s)],
        &["kb", "add", "mykb", &kb_s, "--force", "--format", "text"],
    );
    assert_eq!(kc_force, 0, "stderr: {ke_force}");
    assert!(k_out_force.contains("replaced: unparseable host config"));
}

#[test]
fn cli_host_config_rewrite_protection_for_mcp_setup() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    std::fs::create_dir_all(&ws).unwrap();

    let mcp_path = ws.join(".mcp.json");
    std::fs::write(&mcp_path, r#"{"mcpServers":{"other":{"command":"echo"}}}"#).unwrap();
    let (mc1, _, me1) = run_fes_isolated(&cache, &ws, &[], &["mcp-setup", "--project"]);
    assert_eq!(mc1, 0, "stderr: {me1}");

    let (mc_refuse, _, me_refuse) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &[
            "mcp-setup",
            "--project",
            "--command",
            "custom-fes2",
            "--format",
            "json",
        ],
    );
    assert_eq!(mc_refuse, 1);
    assert!(me_refuse.contains("CONFLICT") && me_refuse.contains("mcpServers.fes2"));

    let (mc_force, m_out_force, me_force) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &[
            "mcp-setup",
            "--project",
            "--command",
            "custom-fes2",
            "--force",
            "--format",
            "json",
        ],
    );
    assert_eq!(mc_force, 0, "stderr: {me_force}");
    let m_json: Value = serde_json::from_str(&m_out_force).unwrap();
    assert!(m_json["replaced"]
        .as_str()
        .unwrap()
        .contains("mcpServers.fes2"));
    let updated_mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(&mcp_path).unwrap()).unwrap();
    assert_eq!(updated_mcp["mcpServers"]["other"]["command"], "echo");
    assert_eq!(updated_mcp["mcpServers"]["fes2"]["command"], "custom-fes2");

    std::fs::write(&mcp_path, "{broken json").unwrap();
    let (mc_bad, _, me_bad) = run_fes_isolated(&cache, &ws, &[], &["mcp-setup", "--project"]);
    assert_eq!(mc_bad, 1);
    assert!(me_bad.contains("refusing lossy rewrite"));
    assert_eq!(std::fs::read_to_string(&mcp_path).unwrap(), "{broken json");

    let (mc_fix, m_fix_out, me_fix) = run_fes_isolated(
        &cache,
        &ws,
        &[],
        &["mcp-setup", "--project", "--force", "--format", "yaml"],
    );
    assert_eq!(mc_fix, 0, "stderr: {me_fix}");
    let m_fix_yaml = fes2_model::yaml::parse_value(&m_fix_out).expect("parse yaml output");
    assert_eq!(
        m_fix_yaml["ok"],
        Value::Bool(true),
        "yaml output must preserve ok: true envelope: {m_fix_out}"
    );
    assert!(
        m_fix_yaml["written"].as_str().is_some(),
        "yaml output must preserve written path: {m_fix_out}"
    );
    assert!(
        m_fix_yaml["replaced"]
            .as_str()
            .is_some_and(|s| s.starts_with("unparseable .mcp.json")),
        "yaml output must preserve replaced envelope: {m_fix_out}"
    );
}

#[test]
fn render_error_surfaces_sanitized_left_behind_in_json_and_text() {
    let err = FesError::new(ErrorCode::IoError, "compound write failed").with_left_behind(vec![
        "/tmp/\x1b[31mevil\x1b[0m/file.txt (file was modified after creation; preserved)"
            .to_owned(),
    ]);

    let json_rendered = render_error(&err, OutputFormat::Json);
    let parsed: Value = serde_json::from_str(&json_rendered).unwrap();
    assert_eq!(parsed["error"]["left_behind"].as_array().unwrap().len(), 1);
    assert!(parsed["error"]["left_behind"][0]
        .as_str()
        .unwrap()
        .contains("modified after creation"));

    let text_rendered = render_error(&err, OutputFormat::Text);
    assert!(text_rendered.contains("left behind:"));
    assert!(
        !text_rendered.contains('\x1b'),
        "ANSI escape must be sanitized in text error output: {text_rendered}"
    );
    assert!(text_rendered.contains("\\x1b[31mevil\\x1b[0m"));
}

#[test]
fn cli_init_rollback_leaves_zero_partial_files_on_failure() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("blocked-init");
    std::fs::create_dir_all(target.join(".gitignore")).unwrap();
    std::fs::write(target.join("keep.txt"), b"preexisting").unwrap();

    let (code, _, err) = run_fes_isolated(
        &cache,
        tmp.path(),
        &[],
        &["init", target.to_str().unwrap(), "--template", "notes"],
    );
    assert_ne!(
        code, 0,
        "init should fail on .gitignore directory blocker: {err}"
    );
    assert!(!target.join("kb.yaml").exists());
    assert!(!target.join(".kb").exists());
    assert_eq!(
        std::fs::read(target.join("keep.txt")).unwrap(),
        b"preexisting"
    );
}

#[test]
fn cli_library_which_and_diff_sanitize_control_chars_in_human_output() {
    let cache = TestCache::new();
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    let kb_a = repo.join("alpha");
    create_sample_kb(&kb_a, "alpha");

    // Library name with ANSI escape and markdown pipe to verify s_in & esc_cell sanitization
    std::fs::write(
        repo.join(".fes2-library.toml"),
        "library = \"safe\\u001b[31m|evil\"\n[kbs]\nalpha = \"alpha\"\n",
    )
    .unwrap();
    let other_toml = tmp.path().join("other.fes2-library.toml");
    std::fs::write(
        &other_toml,
        format!(
            "library = \"other\\u001b[32m|lib\"\n[kbs]\nalpha = {{ path = '{}', read_only = true }}\n",
            kb_a.display()
        ),
    )
    .unwrap();

    for fmt in ["text", "markdown"] {
        let (wc, w_out, w_err) =
            run_fes_isolated(&cache, &repo, &[], &["library", "which", "--format", fmt]);
        assert_eq!(wc, 0, "which {fmt} stderr: {w_err}");
        assert!(
            !w_out.contains('\x1b'),
            "which {fmt} leaked raw ESC: {w_out}"
        );
        assert!(w_out.contains("\\x1b[31m"), "which {fmt}: {w_out}");

        let (dc, d_out, d_err) = run_fes_isolated(
            &cache,
            &repo,
            &[],
            &[
                "library",
                "diff",
                "--other",
                other_toml.to_str().unwrap(),
                "--format",
                fmt,
            ],
        );
        assert_eq!(dc, 0, "diff {fmt} stderr: {d_err}");
        assert!(
            !d_out.contains('\x1b'),
            "diff {fmt} leaked raw ESC: {d_out}"
        );
        assert!(d_out.contains("\\x1b[32m"), "diff {fmt}: {d_out}");
    }
}
