use fes2_engine::Engine;
use fes2_model::{InitRequest, InitTemplate, KbSchema, Request};
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::Value;
#[cfg(unix)]
use std::collections::BTreeSet;
use std::error::Error;
#[cfg(unix)]
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;
type CmdOutput = Result<(i32, String, String), Box<dyn Error>>;

fn run_fes(cwd: &Path, env: &[(&str, &str)], args: &[&str]) -> CmdOutput {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C").arg(cwd).args(args);
    cmd.env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_FORMAT")
        .env("FES2_NO_DAEMON", "1");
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

fn run_fes_text_ok(
    cwd: &Path,
    env: &[(&str, &str)],
    args: &[&str],
) -> Result<String, Box<dyn Error>> {
    let mut full = vec!["--format", "text"];
    full.extend_from_slice(args);
    let (code, out, err) = run_fes(cwd, env, &full)?;
    assert_eq!(code, 0, "args={args:?} stderr={err}");
    Ok(out)
}

#[cfg(unix)]
fn raw_http(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    raw_req: &str,
) -> Result<(u16, String), Box<dyn Error>> {
    let mut stream = daemon.open_http_pair_stream()?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.write_all(raw_req.as_bytes())?;
    stream.flush()?;
    let mut resp = String::new();
    stream.read_to_string(&mut resp)?;
    let (hdrs, body) = resp
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("malformed HTTP response: {resp}"))?;
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("missing status code: {hdrs}"))?;
    Ok((status, body.to_owned()))
}

fn init_experiment_kb(root: &Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let kb_dir = root.join("lab");
    std::fs::create_dir_all(&kb_dir)?;
    std::fs::write(
        kb_dir.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: lab\n",
            "types:\n",
            "  experiment:\n",
            "    default_path: \"experiments/{id}.md\"\n",
            "    fields:\n",
            "      kind: { type: select, options: [benchmark, ablation, survey], required: true }\n",
        ),
    )?;
    Ok(kb_dir)
}

#[test]
fn validation_failed_text_shows_expected_options() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = init_experiment_kb(tmp.path())?;
    let cache = tmp.path().join("cache");
    let cache_s = cache.to_string_lossy().into_owned();
    let env = [("FES2_CACHE_DIR", cache_s.as_str())];

    let (bad_code, _, bad_err) = run_fes(
        &kb_dir,
        &env,
        &[
            "--format",
            "text",
            "create",
            "-t",
            "experiment",
            "--id",
            "exp-bad",
            "--title",
            "Bad Kind",
            "-f",
            "kind=bogus",
        ],
    )?;
    assert_eq!(bad_code, 1, "stderr={bad_err}");
    assert!(
        bad_err.contains("(expected: benchmark | ablation | survey)"),
        "missing expected options in text error: {bad_err}"
    );
    Ok(())
}

#[test]
fn meta_text_output_shows_ids_verdicts_open_and_resolved() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = init_experiment_kb(tmp.path())?;
    let cache = tmp.path().join("cache");
    let cache_s = cache.to_string_lossy().into_owned();
    let env = [("FES2_CACHE_DIR", cache_s.as_str())];

    run_fes_text_ok(
        &kb_dir,
        &env,
        &[
            "create",
            "-t",
            "experiment",
            "--id",
            "exp-1",
            "--title",
            "Latency Run",
            "-f",
            "kind=benchmark",
            "--body",
            "Measured 12ms p99.",
        ],
    )?;

    let v_out = run_fes_text_ok(
        &kb_dir,
        &env,
        &[
            "meta",
            "verify",
            "exp-1",
            "--source",
            "bench-log-2026.csv",
            "--source-tier",
            "1A",
            "--note",
            "Confirmed p99",
        ],
    )?;
    assert!(
        v_out.contains("m-") && v_out.contains("verdict=verified") && v_out.contains("[FRESH]")
    );

    let s_out = run_fes_text_ok(
        &kb_dir,
        &env,
        &[
            "meta",
            "sweep",
            "exp-1",
            "--scope",
            "regressions-2026",
            "--verdict",
            "supports_absence",
            "--note",
            "No regressions",
        ],
    )?;
    assert!(s_out.contains("verdict=supports_absence"), "out={s_out}");

    let c_out = run_fes_text_ok(
        &kb_dir,
        &env,
        &["meta", "challenge", "exp-1", "--note", "Warm-cache bias"],
    )?;
    let challenge_id = c_out
        .lines()
        .find(|l| l.contains("challenge") && l.contains("[OPEN]"))
        .and_then(|l| l.split_whitespace().find(|t| t.starts_with("m-")))
        .map(str::to_owned)
        .ok_or_else(|| format!("missing m-... challenge ID in text output:\n{c_out}"))?;

    let r_out = run_fes_text_ok(
        &kb_dir,
        &env,
        &[
            "meta",
            "resolve",
            "exp-1",
            "--challenge",
            &challenge_id,
            "--note",
            "Reproduced cold-cache",
        ],
    )?;
    assert!(r_out.contains(&challenge_id) && r_out.contains("[RESOLVED]"));
    assert!(!r_out.contains("[OPEN]"));

    let f_out = run_fes_text_ok(
        &kb_dir,
        &env,
        &["meta", "list", "exp-1", "--kind", "challenge"],
    )?;
    assert!(f_out.contains(&challenge_id) && f_out.contains("[RESOLVED]"));
    Ok(())
}

#[cfg(unix)]
fn sample_every_request_json() -> &'static [&'static str] {
    &[
        r#"{"op":"init","params":{}}"#,
        r#"{"op":"orient","params":{}}"#,
        r#"{"op":"query","params":{}}"#,
        r#"{"op":"get","params":{"id":"a"}}"#,
        r#"{"op":"get_many","params":[]}"#,
        r#"{"op":"section","params":{"id":"a"}}"#,
        r#"{"op":"create","params":{"title":"t"}}"#,
        r#"{"op":"patch","params":{"id":"a","ops":[]}}"#,
        r#"{"op":"move","params":{"id":"a","new_rel_path":"b.md"}}"#,
        r#"{"op":"delete","params":{"id":"a"}}"#,
        r#"{"op":"meta_append","params":{"id":"a","kind":"comment","note":"n"}}"#,
        r#"{"op":"meta_resolve","params":{"id":"a","challenge_id":"m-1-0","note":"n"}}"#,
        r#"{"op":"meta_list","params":{"id":"a"}}"#,
        r#"{"op":"claims","params":{"id":"a"}}"#,
        r#"{"op":"meta_stale_diff","params":{"id":"a"}}"#,
        r#"{"op":"meta_ingest_proviso","params":{"id":"a","mode":"sweep","payload":{}}}"#,
        r#"{"op":"meta_inline","params":{"dry_run":true}}"#,
        r#"{"op":"neighbors","params":{"id":"a"}}"#,
        r#"{"op":"schema","params":{}}"#,
        r#"{"op":"lint","params":{}}"#,
        r#"{"op":"feedback","params":{"slug":"s","friction":"f"}}"#,
        r#"{"op":"queue_board","params":{}}"#,
        r#"{"op":"queue_ready","params":{}}"#,
        r#"{"op":"queue_check_ready","params":{"id":"a"}}"#,
        r#"{"op":"queue_review_queue","params":{}}"#,
        r#"{"op":"queue_oldest","params":{}}"#,
        r#"{"op":"queue_retest_due","params":{}}"#,
        r#"{"op":"queue_asks","params":{}}"#,
        r#"{"op":"queue_pull_next","params":{}}"#,
        r#"{"op":"queue_claim","params":{"id":"a","worker_id":"w"}}"#,
        r#"{"op":"queue_heartbeat","params":{"id":"a","worker_id":"w"}}"#,
        r#"{"op":"queue_release","params":{"id":"a"}}"#,
        r#"{"op":"queue_submit","params":{"id":"a"}}"#,
        r#"{"op":"queue_review","params":{"id":"a","verdict":"approved"}}"#,
        r#"{"op":"queue_park","params":{"id":"a","awaiting":"human"}}"#,
        r#"{"op":"queue_unpark","params":{"id":"a"}}"#,
        r#"{"op":"queue_absorb","params":{"id":"a","note":"n"}}"#,
        r#"{"op":"queue_transition","params":{"id":"a","to_status":"done"}}"#,
        r#"{"op":"queue_pulse","params":{}}"#,
        r#"{"op":"commit","params":{"ids":["a"],"message":"m"}}"#,
        r#"{"op":"artifact_attach","params":{}}"#,
        r#"{"op":"artifact_attach_layer","params":{"source_hash":"0000000000000000000000000000000000000000000000000000000000000000","layer_kind":"ocr_text"}}"#,
        r#"{"op":"artifact_ingest_proviso","params":{"payload":{}}}"#,
        r#"{"op":"artifact_verify","params":{}}"#,
        r#"{"op":"artifact_slice","params":{"hash":"0000000000000000000000000000000000000000000000000000000000000000","locator":"line:1"}}"#,
        r#"{"op":"migrate","params":{"source":"."}}"#,
        r#"{"op":"cache_gc","params":{"dry_run":true}}"#,
        r#"{"op":"sync","params":{}}"#,
        r#"{"op":"health","params":{}}"#,
    ]
}

#[cfg(unix)]
fn assert_duplicate_auth_headers_rejected(
    daemon: &fes2_surfaces::daemon::DaemonHandle,
    addr: std::net::SocketAddr,
    tok: &str,
) -> TestResult {
    for dup_req in [
        format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer bad\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
        format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nauthorization: Bearer bad\r\nConnection: close\r\n\r\n"),
        format!("GET /api/v2/health HTTP/1.1\r\nHost: {addr}\r\nX-Fes2-Token: bad\r\nX-Fes2-Token: {tok}\r\nConnection: close\r\n\r\n"),
    ] {
        let (st, body) = raw_http(daemon, &dup_req)?;
        assert_eq!(st, 400, "expected 400 for duplicate auth header, body={body}");
        assert!(body.contains("duplicate"), "body={body}");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn http_rpc_unit_params_discovery_completeness_and_duplicate_auth_headers() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("rpc-kb".into()),
            template: InitTemplate::Notes,
        }))?;

    let samples: Vec<Request> = sample_every_request_json()
        .iter()
        .map(|raw| serde_json::from_str::<Request>(raw))
        .collect::<Result<_, _>>()?;
    let sample_all: BTreeSet<&str> = samples.iter().map(Request::op_name).collect();
    let declared_all: BTreeSet<&str> = Request::all_op_names().iter().copied().collect();
    assert_eq!(sample_all, declared_all);
    let sample_http: BTreeSet<&str> = samples
        .iter()
        .filter(|r| !r.is_host_local_only())
        .map(Request::op_name)
        .collect();
    let declared_http: BTreeSet<&str> = Request::http_rpc_op_names().iter().copied().collect();
    assert_eq!(sample_http, declared_http);

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let addr = daemon.http_addr();
    let tok = daemon.token().to_owned();

    let (disc_st, disc_body) = raw_http(
        &daemon,
        &format!("GET /api/v2 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nConnection: close\r\n\r\n"),
    )?;
    assert_eq!(disc_st, 200, "body={disc_body}");
    let disc: Value = serde_json::from_str(&disc_body)?;
    let rpc_ops = disc["rpc_ops"]
        .as_object()
        .ok_or("missing rpc_ops object")?;
    let disc_keys: BTreeSet<&str> = rpc_ops.keys().map(String::as_str).collect();
    assert_eq!(disc_keys, declared_http);
    for op in [
        "get_many",
        "section",
        "move",
        "delete",
        "meta_resolve",
        "neighbors",
        "queue_pulse",
        "health",
    ] {
        assert!(
            rpc_ops[op].get("params").is_some(),
            "missing params for {op}"
        );
    }
    for local_op in ["init", "migrate", "feedback", "cache_gc"] {
        assert!(!rpc_ops.contains_key(local_op));
    }

    for payload in [r#"{"op":"health"}"#, r#"{"op":"health","params":{}}"#] {
        let req = format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let (st, body) = raw_http(&daemon, &req)?;
        assert_eq!(st, 200, "payload={payload} body={body}");
        let env: Value = serde_json::from_str(&body)?;
        assert_eq!(env["ok"], true, "payload={payload} env={env}");
        assert_eq!(env["kind"], "health", "payload={payload} env={env}");
    }

    for bad_payload in [
        r#"{"op":"health","params":{"unexpected":true}}"#,
        r#"{"op":"health","params":null}"#,
        r#"{"op":"health","params":[]}"#,
        r#"{"op":"health","extra":1}"#,
    ] {
        let req = format!(
            "POST /api/v2/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {tok}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{bad_payload}",
            bad_payload.len()
        );
        let (st, body) = raw_http(&daemon, &req)?;
        assert_eq!(st, 400, "bad_payload={bad_payload} body={body}");
        let env: Value = serde_json::from_str(&body)?;
        assert_eq!(env["error"]["code"], "INVALID_ARGUMENT");
    }

    assert_duplicate_auth_headers_rejected(&daemon, addr, &tok)?;
    daemon.shutdown();
    Ok(())
}

#[test]
fn missing_fes2_config_fallback_and_batch_uniform_envelope() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let ws = tmp.path().join("ws");
    let kb_dir = ws.join("notes");
    let empty_dir = tmp.path().join("empty");
    std::fs::create_dir_all(&empty_dir)?;
    let missing_cfg = tmp.path().join("not-created-yet.toml");

    Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("notes".into()),
            template: InitTemplate::Notes,
        }))?;
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"ws-local\"\n[kbs]\nnotes = \"notes\"\n",
    )?;

    let cache_s = cache.to_string_lossy().into_owned();
    let cfg_s = missing_cfg.to_string_lossy().into_owned();
    let env_missing = [
        ("FES2_CACHE_DIR", cache_s.as_str()),
        ("FES2_CONFIG", cfg_s.as_str()),
    ];

    let (c_kb, out_kb, err_kb) = run_fes(&kb_dir, &env_missing, &["health", "--json"])?;
    assert_eq!(c_kb, 0, "stderr={err_kb}");
    assert_eq!(
        serde_json::from_str::<Value>(&out_kb)?["library"],
        "ws-local"
    );

    let (c_ws, out_ws, err_ws) = run_fes(&ws, &env_missing, &["health", "--json"])?;
    assert_eq!(c_ws, 0, "stderr={err_ws}");
    assert_eq!(
        serde_json::from_str::<Value>(&out_ws)?["library"],
        "ws-local"
    );

    let (c_empty, _, err_empty) = run_fes(&empty_dir, &env_missing, &["health", "--json"])?;
    assert_ne!(c_empty, 0);
    let empty_err_json: Value = serde_json::from_str(&err_empty)?;
    assert_eq!(empty_err_json["error"]["code"], "KB_NOT_FOUND");
    assert!(empty_err_json["error"]["message"]
        .as_str()
        .unwrap_or("")
        .contains("not-created-yet.toml"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", &ws.to_string_lossy(), "batch"])
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_CONFIG", &missing_cfg)
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    {
        let mut stdin = child.stdin.take().ok_or("missing stdin")?;
        writeln!(stdin, "[\"health\"]")?;
        writeln!(stdin, "{{\"not\":\"an-array\"}}")?;
        writeln!(stdin, "[\"get\", \"missing-id\"]")?;
        stdin.flush()?;
    }
    let out = child.wait_with_output()?;
    assert_eq!(out.status.code(), Some(2));
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(lines.len(), 3, "lines={lines:?}");
    assert_eq!(lines[0]["ok"], true);
    assert_eq!(lines[0]["step"], 0);
    assert_eq!(lines[1]["ok"], false);
    assert_eq!(lines[1]["step"], 1);
    assert_eq!(lines[1]["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(lines[2]["ok"], false);
    assert_eq!(lines[2]["step"], 2);
    assert_eq!(lines[2]["error"]["code"], "NOT_FOUND");
    Ok(())
}

#[test]
fn cli_help_polish_and_kb_yaml_reference_examples() -> TestResult {
    let tmp = TempDir::new()?;
    let (h_top_code, h_top, _) = run_fes(tmp.path(), &[], &["--help"])?;
    assert_eq!(h_top_code, 0);
    assert!(h_top.contains("Global Options:"), "top help:\n{h_top}");

    let (h_q_code, h_q, _) = run_fes(tmp.path(), &[], &["query", "--help"])?;
    assert_eq!(h_q_code, 0);
    assert!(h_q.contains("Global Options:"), "query help:\n{h_q}");

    let (h_b_code, h_b, _) = run_fes(tmp.path(), &[], &["batch", "--help"])?;
    assert_eq!(h_b_code, 0);
    assert!(
        h_b.contains(r#"{"ok":true,"step":0"#) && h_b.contains(r#"{"ok":false,"step":1"#),
        "batch help missing envelope example:\n{h_b}"
    );

    let (h_v_code, h_v, _) = run_fes(tmp.path(), &[], &["meta", "verify", "--help"])?;
    assert_eq!(h_v_code, 0);
    assert!(
        !h_v.contains("ADR-0008"),
        "meta verify help cites ADR-0008:\n{h_v}"
    );
    assert!(
        h_v.contains("1A")
            && h_v.contains("1B")
            && h_v.contains("Tier `3`")
            && h_v.contains("kb:<id>"),
        "meta verify help missing provenance/tier rules:\n{h_v}"
    );

    let ref_schema = concat!(
        "version: 2\n",
        "name: ref-check\n",
        "ignore_globs: [\"**/README*.md\", \"scratch/**\"]\n",
        "epistemic:\n",
        "  require_primary_tier: true\n",
        "  allow_kb_self_citation: false\n",
        "relations:\n",
        "  subtask_of: { inverse: has_subtask, topology: tree, parent: dst }\n",
        "  depends_on: { inverse: depended_on_by, epistemic_role: depends_on, topology: dag }\n",
        "types:\n",
        "  experiment:\n",
        "    default_path: \"experiments/{id}.md\"\n",
        "    fields:\n",
        "      seq: { type: sequence, format: \"{:04}\" }\n",
        "      kind: { type: select, options: [benchmark, ablation, survey], required: true }\n",
        "      score: { type: number }\n",
        "      published: { type: boolean, default: false }\n",
        "      run_date: { type: date }\n",
        "      subtask_of: { type: ref, target_types: [experiment], inverse: has_subtask }\n",
        "      depends_on: { type: ref_list, target_types: [experiment], inverse: depended_on_by }\n",
        "      meta_obj: { type: object, properties: { note: { type: text } } }\n",
        "      tags_extra: { type: list, items: { type: text } }\n",
    );
    let parsed = KbSchema::parse_yaml(ref_schema)?;
    assert_eq!(parsed.version, 2);
    assert_eq!(parsed.ignore_globs.len(), 2);
    Ok(())
}
