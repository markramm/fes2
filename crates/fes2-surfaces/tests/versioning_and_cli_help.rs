#[cfg(unix)]
use fes2_engine::Engine;
#[cfg(unix)]
use fes2_model::{InitRequest, InitTemplate, Request};
use fes2_model::{
    HTTP_API_VERSION, INDEX_SCHEMA_VERSION, KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
    LEASE_SCHEMA_VERSION, MCP_PROTOCOL_VERSION, MCP_STATIC_TOOL_COUNT, MCP_TOOL_CONTRACT_VERSION,
};
use serde_json::Value;
use std::error::Error;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn fes_bin() -> &'static str {
    env!("CARGO_BIN_EXE_fes2")
}

fn run_fes(args: &[&str], env: &[(&str, &str)]) -> Result<(i32, String, String), Box<dyn Error>> {
    let mut cmd = Command::new(fes_bin());
    cmd.args(args)
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_FORMAT")
        .env_remove("XDG_CONFIG_HOME");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[test]
fn cli_version_subcommand_and_dash_v_banner() -> TestResult {
    let (code_v, out_v, err_v) = run_fes(&["--version"], &[])?;
    assert_eq!(code_v, 0, "stderr={err_v}");
    let banner = out_v.trim();
    assert!(
        banner.starts_with(&format!("fes2 {} (", env!("CARGO_PKG_VERSION"))),
        "{banner}"
    );
    assert!(
        banner.contains(&format!("api={HTTP_API_VERSION}")),
        "{banner}"
    );
    assert!(
        banner.contains(&format!("schema=v{KB_SCHEMA_VERSION_MAX}")),
        "{banner}"
    );
    assert!(
        banner.contains(&format!("index=v{INDEX_SCHEMA_VERSION}")),
        "{banner}"
    );
    assert!(
        banner.contains(&format!("lease_schema=v{LEASE_SCHEMA_VERSION}")),
        "{banner}"
    );
    assert!(
        banner.contains(&format!("exe={}", fes_bin())),
        "expected executable path in --version banner: {banner}"
    );

    let (code_json, out_json, err_json) = run_fes(&["version", "--format", "json"], &[])?;
    assert_eq!(code_json, 0, "stderr={err_json}");
    let v: Value = serde_json::from_str(&out_json)?;
    assert_eq!(v["binary_version"], env!("CARGO_PKG_VERSION"));
    assert!(v["git_sha"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(v["build_target"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(v["api_version"], HTTP_API_VERSION);
    assert_eq!(v["supported_api_versions"], serde_json::json!(["v2"]));
    assert_eq!(v["mcp_protocol_version"], MCP_PROTOCOL_VERSION);
    assert_eq!(v["mcp_tool_contract_version"], MCP_TOOL_CONTRACT_VERSION);
    assert_eq!(v["kb_schema_version_min"], KB_SCHEMA_VERSION_MIN);
    assert_eq!(v["kb_schema_version_max"], KB_SCHEMA_VERSION_MAX);
    assert_eq!(v["index_schema_version"], INDEX_SCHEMA_VERSION);
    assert_eq!(v["lease_schema_version"], LEASE_SCHEMA_VERSION);
    assert_eq!(v["exe_path"], fes_bin());
    assert_eq!(v["mcp_tool_count"], MCP_STATIC_TOOL_COUNT);
    assert!(v["features"]["semantic"].is_boolean());
    assert_eq!(v["features"]["assets"], true);
    assert_eq!(v["features"]["batch_rpc"], true);
    assert_eq!(v["features"]["sse_replay"], true);
    assert_eq!(v["features"]["layered_artifacts"], true);

    for fmt in ["text", "yaml", "markdown"] {
        let (code, out, err) = run_fes(&["version", "--format", fmt], &[])?;
        assert_eq!(code, 0, "fmt={fmt} stderr={err}");
        assert!(
            out.contains(env!("CARGO_PKG_VERSION")),
            "fmt={fmt} out={out}"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_api_v2_discovery_version_metadata_and_header() -> TestResult {
    use fes2_surfaces::daemon::{start_daemon, DaemonConfig};

    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("demo");
    let cache_dir = tmp.path().join("cache");
    Engine::new(tmp.path())
        .with_cache_dir(&cache_dir)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("demo".into()),
            template: InitTemplate::Notes,
        }))?;

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 60_000,
        authorizer: None,
    })?;
    let tok = daemon.token().to_owned();
    let host = daemon.http_addr();

    let send_req = |raw: &str| -> Result<(u16, String, String), Box<dyn Error>> {
        let mut s = daemon.open_http_pair_stream()?;
        s.set_read_timeout(Some(Duration::from_secs(5)))?;
        s.write_all(raw.as_bytes())?;
        s.flush()?;
        let mut buf = String::new();
        s.read_to_string(&mut buf)?;
        let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
        let status = hdrs
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        Ok((status, hdrs.to_owned(), body.to_owned()))
    };

    let disc_req = format!(
        "GET /api/v2 HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
    );
    let (status, hdrs, body) = send_req(&disc_req)?;
    assert_eq!(status, 200);
    assert!(
        hdrs.contains("X-Fes2-Api-Version: v2\r\n"),
        "missing version header: {hdrs}"
    );
    let disc: Value = serde_json::from_str(&body)?;
    assert_eq!(disc["ok"], true);
    assert_eq!(disc["api_version"], "v2");
    assert_eq!(disc["supported_api_versions"], serde_json::json!(["v2"]));
    assert_eq!(disc["binary_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        disc["kb_schema_version_range"]["min"],
        KB_SCHEMA_VERSION_MIN
    );
    assert_eq!(
        disc["kb_schema_version_range"]["max"],
        KB_SCHEMA_VERSION_MAX
    );
    assert_eq!(disc["index_schema_version"], INDEX_SCHEMA_VERSION);
    assert_eq!(disc["mcp_tool_count"], 15);
    assert_eq!(disc["features"]["semantic"], cfg!(feature = "semantic"));
    assert_eq!(disc["features"]["assets"], true);
    assert_eq!(disc["features"]["batch_rpc"], true);
    assert_eq!(disc["features"]["sse_replay"], true);
    assert_eq!(disc["features"]["layered_artifacts"], true);
    assert_eq!(disc["deprecation_policy"]["additive_within_major"], true);
    assert_eq!(
        disc["deprecation_policy"]["breaking_uses_new_prefix"],
        "/api/v3"
    );
    assert_eq!(
        disc["deprecation_policy"]["headers"],
        serde_json::json!(["Deprecation", "Sunset", "Link"])
    );

    let health_req = format!(
        "GET /api/v2/health HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"
    );
    let (hst, hhdrs, _) = send_req(&health_req)?;
    assert_eq!(hst, 200);
    assert!(hhdrs.contains("X-Fes2-Api-Version: v2\r\n"), "{hhdrs}");
    Ok(())
}

#[test]
fn future_kb_yaml_and_future_sqlite_cache_emit_actionable_diagnostics() -> TestResult {
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    let cache_s = cache_dir.to_string_lossy().into_owned();

    // 1. Future kb.yaml with `version: 99`
    let future_schema_kb = tmp.path().join("future-schema-kb");
    std::fs::create_dir_all(&future_schema_kb)?;
    std::fs::write(
        future_schema_kb.join("kb.yaml"),
        "version: 99\nname: future\ntypes:\n  note: { fields: {} }\n",
    )?;
    let kb_s = future_schema_kb.to_string_lossy().into_owned();
    let (code, _, err) = run_fes(
        &["-C", &kb_s, "--format", "json", "health"],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(code, 1, "expected domain refusal exit 1, stderr={err}");
    let err_json: Value = serde_json::from_str(&err)?;
    let eobj = &err_json["error"];
    assert_eq!(eobj["code"], "SCHEMA_MISMATCH");
    let msg = eobj["message"].as_str().unwrap_or("");
    let sug = eobj["suggestion"].as_str().unwrap_or("");
    assert!(msg.contains("99") && msg.contains("1..=2"), "msg={msg}");
    assert!(msg.contains(env!("CARGO_PKG_VERSION")), "msg={msg}");
    assert!(sug.contains("Upgrade fes2"), "sug={sug}");

    // 2. Future SQLite cache DB (`user_version = 999` patched into SQLite header bytes 60..64)
    let live_kb = tmp.path().join("live-kb");
    let live_s = live_kb.to_string_lossy().into_owned();
    let (ic, _, ie) = run_fes(
        &["init", &live_s, "--name", "live", "--template", "notes"],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(ic, 0, "init failed: {ie}");
    let (sc, _, se) = run_fes(&["-C", &live_s, "sync"], &[("FES2_CACHE_DIR", &cache_s)])?;
    assert_eq!(sc, 0, "sync failed: {se}");

    let db_path = find_index_db(&cache_dir)?;
    let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
    let mut bytes = std::fs::read(&db_path)?;
    assert!(bytes.len() >= 100, "unexpected sqlite header size");
    bytes[60..64].copy_from_slice(&999_i32.to_be_bytes());
    std::fs::write(&db_path, &bytes)?;

    let (fc, _, fe) = run_fes(
        &["-C", &live_s, "--format", "json", "health"],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(fc, 1, "expected exit 1 on future index schema, stderr={fe}");
    let ferr: Value = serde_json::from_str(&fe)?;
    let fobj = &ferr["error"];
    assert_eq!(fobj["code"], "SCHEMA_MISMATCH");
    let fmsg = fobj["message"].as_str().unwrap_or("");
    let fsug = fobj["suggestion"].as_str().unwrap_or("");
    assert!(fmsg.contains("v999"), "fmsg={fmsg}");
    assert!(
        fsug.contains("Upgrade fes2") && fsug.contains("fes sync"),
        "fsug={fsug}"
    );
    Ok(())
}

fn find_index_db(cache_dir: &Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
    for entry in std::fs::read_dir(cache_dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".db") && name != "leases.db" {
            return Ok(path);
        }
    }
    Err("expected derived index .db file in cache dir".into())
}

#[test]
fn future_lease_db_schema_allows_reads_and_self_diagnoses_queue_ops() -> TestResult {
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&cache_dir)?;
    let cache_s = cache_dir.to_string_lossy().into_owned();
    let kb_dir = tmp.path().join("lease-kb");
    let kb_s = kb_dir.to_string_lossy().into_owned();

    let (ic, _, ie) = run_fes(
        &["init", &kb_s, "--name", "demo", "--template", "notes"],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(ic, 0, "init failed: {ie}");

    let (cc, cout, ce) = run_fes(
        &[
            "-C",
            &kb_s,
            "--format",
            "json",
            "create",
            "-t",
            "note",
            "--title",
            "Lease Resilience Note",
            "--body",
            "Body text for read-only verification.",
        ],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(cc, 0, "create failed: {ce}");
    let created: Value = serde_json::from_str(&cout)?;
    let id = created["id"].as_str().ok_or("missing created id")?;

    let (sc, _, se) = run_fes(&["-C", &kb_s, "sync"], &[("FES2_CACHE_DIR", &cache_s)])?;
    assert_eq!(sc, 0, "sync failed: {se}");

    // Stamp leases.db PRAGMA user_version = 99 (simulating a newer binary sharing cache dir).
    let leases_db = cache_dir.join("leases.db");
    if !leases_db.is_file() {
        let (qc, _, qe) = run_fes(
            &["-C", &kb_s, "queue", "board"],
            &[("FES2_CACHE_DIR", &cache_s)],
        )?;
        assert_eq!(qc, 0, "queue board failed to create leases.db: {qe}");
    }
    assert!(leases_db.is_file(), "expected leases.db in cache dir");
    let _ = std::fs::remove_file(format!("{}-wal", leases_db.display()));
    let _ = std::fs::remove_file(format!("{}-shm", leases_db.display()));
    let mut bytes = std::fs::read(&leases_db)?;
    assert!(bytes.len() >= 100, "unexpected sqlite header size");
    bytes[60..64].copy_from_slice(&99_i32.to_be_bytes());
    std::fs::write(&leases_db, &bytes)?;

    // (a) Pure read-only commands must all succeed without touching leases.db.
    for args in [
        vec!["-C", &kb_s, "--format", "json", "query", "Lease"],
        vec!["-C", &kb_s, "--format", "json", "get", id],
        vec!["-C", &kb_s, "--format", "json", "lint"],
        vec!["-C", &kb_s, "--format", "json", "schema"],
        vec!["-C", &kb_s, "--format", "json", "neighbors", id],
        vec!["-C", &kb_s, "--format", "json", "meta", "list", id],
        vec!["-C", &kb_s, "--format", "json", "orient"],
    ] {
        let (code, stdout, stderr) = run_fes(&args, &[("FES2_CACHE_DIR", &cache_s)])?;
        assert_eq!(
            code, 0,
            "read-only command {args:?} failed with future leases.db: stdout={stdout} stderr={stderr}"
        );
    }

    // (b) Queue/lease command must fail with self-diagnosing SCHEMA_MISMATCH naming lease_schema and exe path.
    let (qc, _, qe) = run_fes(
        &["-C", &kb_s, "--format", "json", "queue", "board"],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(
        qc, 1,
        "expected exit 1 on queue board with future leases.db, stderr={qe}"
    );
    let qerr: Value = serde_json::from_str(&qe)?;
    let qobj = &qerr["error"];
    assert_eq!(qobj["code"], "SCHEMA_MISMATCH");
    let qmsg = qobj["message"].as_str().unwrap_or("");
    let qsug = qobj["suggestion"].as_str().unwrap_or("");
    let expected_schema = format!("lease_schema=v{LEASE_SCHEMA_VERSION}");
    assert!(qmsg.contains("v99"), "qmsg={qmsg}");
    assert!(qmsg.contains(&expected_schema), "qmsg={qmsg}");
    assert!(qmsg.contains(fes_bin()), "qmsg={qmsg}");
    assert!(qsug.contains(&expected_schema), "qsug={qsug}");
    assert!(qsug.contains("leases.db"), "qsug={qsug}");
    assert!(qsug.contains("which -a fes"), "qsug={qsug}");
    assert!(qsug.contains(fes_bin()), "qsug={qsug}");
    Ok(())
}

#[test]
fn help_topic_guides_and_root_help_discoverability() -> TestResult {
    let (rc, rout, rerr) = run_fes(&["--help"], &[])?;
    assert_eq!(rc, 0, "stderr={rerr}");
    for topic in [
        "schema",
        "query-syntax",
        "epistemics",
        "queues",
        "libraries-and-trust",
    ] {
        assert!(rout.contains(topic), "root --help missing topic '{topic}'");
    }

    let expectations: &[(&str, &[&str])] = &[
        (
            "topics",
            &[
                "schema",
                "query-syntax",
                "epistemics",
                "queues",
                "libraries-and-trust",
            ],
        ),
        (
            "schema",
            &["orient_profiles", "state_machine", "protocols", "kb.yaml"],
        ),
        (
            "query-syntax",
            &["--where", "--sort", "--group-by", "--has-meta", "--mode"],
        ),
        (
            "epistemics",
            &["verify", "sweep", "challenge", "resolve", "1A", "stale"],
        ),
        (
            "queues",
            &[
                "board",
                "ready",
                "pull-next",
                "claim",
                "heartbeat",
                "submit",
                "review",
                "park",
                "absorb",
                "release",
            ],
        ),
        (
            "libraries-and-trust",
            &[
                ".fes2-library.toml",
                "read_only",
                "$PROVISO_ARCHIVE",
                "fes library trust",
            ],
        ),
    ];

    for (topic, needles) in expectations {
        let (hc, hout, herr) = run_fes(&["help", topic], &[])?;
        assert_eq!(hc, 0, "help {topic} stderr={herr}");
        for needle in *needles {
            assert!(hout.contains(needle), "fes help {topic} missing '{needle}'");
        }
        let (gc, gout, gerr) = run_fes(&["guide", topic], &[])?;
        assert_eq!(gc, 0, "guide {topic} stderr={gerr}");
        assert_eq!(hout, gout, "help {topic} and guide {topic} diverged");
    }

    let (uc, _, uerr) = run_fes(&["guide", "nonexistent-topic"], &[])?;
    assert_eq!(uc, 2, "expected usage exit 2 on unknown guide topic");
    assert!(uerr.contains("schema"), "unknown guide stderr={uerr}");
    Ok(())
}

#[test]
fn shell_completions_generate_valid_scripts_for_bash_zsh_fish() -> TestResult {
    let checks: &[(&str, &[&str])] = &[
        (
            "bash",
            &[
                "_fes2_completions",
                "complete -F _fes2_completions fes2 fes",
                "query",
                "orient",
                "queue",
                "version",
                "--format",
            ],
        ),
        (
            "zsh",
            &[
                "#compdef fes2 fes",
                "compdef _fes2 fes2 fes",
                "query",
                "orient",
                "queue",
                "version",
                "libraries-and-trust",
            ],
        ),
        (
            "fish",
            &[
                "complete -c fes2",
                "complete -c fes",
                "__fish_use_subcommand",
                "query",
                "orient",
                "queue",
                "version",
                "completions",
            ],
        ),
    ];
    for (shell, needles) in checks {
        let (code, out, err) = run_fes(&["completions", shell], &[])?;
        assert_eq!(code, 0, "completions {shell} stderr={err}");
        for needle in *needles {
            assert!(
                out.contains(needle),
                "completions {shell} missing '{needle}'"
            );
        }
    }
    Ok(())
}

#[test]
fn core_subcommands_include_copy_pasteable_examples_in_help() -> TestResult {
    for subcmd in [
        "init",
        "create",
        "query",
        "orient",
        "queue",
        "kb",
        "library",
        "migrate",
        "serve",
        "mcp-setup",
    ] {
        let (code, out, err) = run_fes(&[subcmd, "--help"], &[])?;
        assert_eq!(code, 0, "{subcmd} --help stderr={err}");
        assert!(
            out.contains("EXAMPLES:"),
            "{subcmd} --help missing EXAMPLES section:\n{out}"
        );
    }
    Ok(())
}

#[test]
fn config_aware_error_hints_respect_xdg_config_home_and_fes2_config() -> TestResult {
    let tmp = TempDir::new()?;
    let cache_dir = tmp.path().join("cache");
    let cache_s = cache_dir.to_string_lossy().into_owned();
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside-kb");
    std::fs::create_dir_all(&ws)?;
    let outside_s = outside.to_string_lossy().into_owned();
    let (ic, _, ie) = run_fes(
        &[
            "init",
            &outside_s,
            "--name",
            "outside",
            "--template",
            "notes",
        ],
        &[("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(ic, 0, "init stderr={ie}");
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"demo\"\n[kbs]\noutside = \"../outside-kb\"\n",
    )?;
    let ws_s = ws.to_string_lossy().into_owned();

    // 1. Respects XDG_CONFIG_HOME when FES2_CONFIG is unset
    let xdg_dir = tmp.path().join("xdg-cfg");
    let xdg_s = xdg_dir.to_string_lossy().into_owned();
    let (c1, _, e1) = run_fes(
        &["-C", &ws_s, "--format", "json", "health"],
        &[("XDG_CONFIG_HOME", &xdg_s), ("FES2_CACHE_DIR", &cache_s)],
    )?;
    assert_eq!(c1, 1, "stderr={e1}");
    let v1: Value = serde_json::from_str(&e1)?;
    assert_eq!(v1["error"]["code"], "LIBRARY_TRUST_VIOLATION");
    let s1 = v1["error"]["suggestion"].as_str().unwrap_or("");
    assert!(s1.contains("fes library trust"), "s1={s1}");
    assert!(
        s1.contains("xdg-cfg"),
        "s1 did not use XDG_CONFIG_HOME: {s1}"
    );

    // 2. Respects explicit FES2_CONFIG over XDG_CONFIG_HOME
    let custom_cfg = tmp.path().join("my-custom-config.toml");
    std::fs::write(&custom_cfg, "")?;
    let custom_s = custom_cfg.to_string_lossy().into_owned();
    let (c2, _, e2) = run_fes(
        &["-C", &ws_s, "--format", "json", "health"],
        &[
            ("FES2_CONFIG", &custom_s),
            ("XDG_CONFIG_HOME", &xdg_s),
            ("FES2_CACHE_DIR", &cache_s),
        ],
    )?;
    assert_eq!(c2, 1, "stderr={e2}");
    let v2: Value = serde_json::from_str(&e2)?;
    let s2 = v2["error"]["suggestion"].as_str().unwrap_or("");
    assert!(s2.contains("fes library trust"), "s2={s2}");
    assert!(s2.contains("my-custom-config.toml"), "s2={s2}");
    Ok(())
}
