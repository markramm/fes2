use fes2_model::{LeaseOutcome, Outcome, QueueReleaseRequest, Request};
use fes2_surfaces::cli_args::OutputFormat;
use fes2_surfaces::daemon::event_for_request;
#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig, DaemonHandle};
use fes2_surfaces::render::render_outcome;
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
#[cfg(unix)]
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn run_fes(cwd: &Path, args: &[&str]) -> Result<(i32, String, String), String> {
    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .env("FES2_CACHE_DIR", cwd.parent().unwrap_or(cwd).join("cache"))
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("run fes failed: {e}"))?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    ))
}

#[cfg(unix)]
fn http_exchange(daemon: &DaemonHandle, req_raw: &str) -> Result<(u16, String, String), String> {
    let mut stream = daemon
        .open_http_pair_stream()
        .map_err(|e| format!("http pair connect: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(req_raw.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    let (hdrs, body) = buf.split_once("\r\n\r\n").unwrap_or((&buf, ""));
    let status = hdrs
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| format!("bad HTTP status line: {hdrs}"))?;
    Ok((status, hdrs.to_owned(), body.to_owned()))
}

#[cfg(unix)]
fn http_post_rpc(daemon: &DaemonHandle, body: &Value) -> Result<(u16, Value), String> {
    let json_body = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let req_raw = format!(
        "POST /api/v2/rpc HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        daemon.token(),
        json_body.len(),
        json_body
    );
    let (code, _, resp) = http_exchange(daemon, &req_raw)?;
    let val: Value = serde_json::from_str(&resp).map_err(|e| format!("{e}: {resp}"))?;
    Ok((code, val))
}

fn setup_three_backlog_items(kb_dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(kb_dir).map_err(|e| e.to_string())?;
    let (code, _, err) = run_fes(kb_dir, &["init", ".", "--template", "software"])?;
    if code != 0 {
        return Err(format!("init failed: {err}"));
    }
    for (id, title, dep, body) in [
        ("b-leaf", "Leaf", "missing-dep", "Leaf body."),
        ("b-mid", "Mid", "b-leaf", "Mid body."),
        (
            "b-root",
            "Root",
            "b-mid",
            "First paragraph.\n\nSecond paragraph has many words to force budget truncation clearly.\n",
        ),
    ] {
        let (c, _, e) = run_fes(
            kb_dir,
            &[
                "create",
                "-t",
                "backlog_item",
                "--id",
                id,
                "--title",
                title,
                "-f",
                "status=accepted",
                "-f",
                "kind=feature",
                "-f",
                &format!("depends_on={dep}"),
                "--body",
                body,
            ],
        )?;
        if c != 0 {
            return Err(format!("create {id} failed: {e}"));
        }
    }
    Ok(())
}

#[test]
fn cli_supersedes_neighbors_lint_schema_and_orient_text() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sw");
    setup_three_backlog_items(&kb_dir)?;

    // Queue board text marks blocked items
    let (bc, board_txt, _) = run_fes(&kb_dir, &["--format", "text", "queue", "board"])?;
    assert_eq!(bc, 0);
    assert!(board_txt.contains("[blocked]"), "board: {board_txt}");

    // Neighbors depth 2 text shows hop=2 via=sw:b-mid
    let (nc, nbr_txt, _) = run_fes(
        &kb_dir,
        &[
            "--format",
            "text",
            "neighbors",
            "b-root",
            "--depth",
            "2",
            "--direction",
            "out",
        ],
    )?;
    assert_eq!(nc, 0);
    assert!(nbr_txt.contains("[hop=2 via=sw:b-mid]"), "nbrs: {nbr_txt}");

    // Orient budget text uses --budget hint instead of --max-lines
    let (oc, orient_txt, _) = run_fes(
        &kb_dir,
        &["--format", "text", "orient", "b-root", "--budget", "5"],
    )?;
    assert_eq!(oc, 0);
    assert!(orient_txt.contains("--budget"), "orient: {orient_txt}");
    assert!(!orient_txt.contains("--max-lines"), "orient: {orient_txt}");

    // Schema text uses commas on states and includes transitions & orient_profiles details
    let (sc, schema_txt, _) = run_fes(&kb_dir, &["--format", "text", "schema"])?;
    assert_eq!(sc, 0);
    assert!(
        schema_txt.contains("transitions:"),
        "schema missing transitions:\n{schema_txt}"
    );
    assert!(
        schema_txt.contains("budget=") && schema_txt.contains("sections=["),
        "schema missing profile details:\n{schema_txt}"
    );
    assert!(
        !schema_txt.contains("proposed -> accepted -> in_progress"),
        "states should be comma-separated:\n{schema_txt}"
    );

    // Lint unknown rule exits non-zero; lint text includes kb prefix + truncated marker
    let (lc_bad, _, lint_err) = run_fes(&kb_dir, &["lint", "--rule", "bogus_rule"])?;
    assert_ne!(lc_bad, 0);
    assert!(lint_err.contains("unknown lint rule"), "{lint_err}");

    let (_, lint_txt, _) = run_fes(&kb_dir, &["--format", "text", "lint", "--limit", "1"])?;
    assert!(lint_txt.contains("sw:"), "missing kb prefix: {lint_txt}");
    assert!(
        lint_txt.contains("truncated"),
        "missing truncated note: {lint_txt}"
    );
    Ok(())
}

#[test]
fn cli_meta_verify_supersedes_flow() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("sw-meta");
    std::fs::create_dir_all(&kb_dir)?;
    assert_eq!(
        run_fes(&kb_dir, &["init", ".", "--template", "notes"])?.0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            &[
                "create",
                "-t",
                "claim",
                "--id",
                "c-sup",
                "--title",
                "Claim",
                "--body",
                "First paragraph.",
            ],
        )?
        .0,
        0
    );

    // Meta verify --supersedes CLI flow
    let (vc1, v1_json_str, verr1) = run_fes(
        &kb_dir,
        &[
            "--json",
            "meta",
            "verify",
            "c-sup",
            "--target",
            "quote",
            "--quote",
            "First paragraph.",
            "--source",
            "doc-1",
            "--note",
            "Initial",
        ],
    )?;
    assert_eq!(vc1, 0, "{verr1}");
    let v1_val: Value = serde_json::from_str(&v1_json_str)?;
    let old_id = v1_val["records"][0]["record"]["id"]
        .as_str()
        .ok_or("missing record id")?
        .to_owned();
    let (vc2, v2_json_str, verr2) = run_fes(
        &kb_dir,
        &[
            "--json",
            "meta",
            "verify",
            "c-sup",
            "--target",
            "quote",
            "--quote",
            "First paragraph.",
            "--supersedes",
            &old_id,
            "--source",
            "doc-2",
            "--note",
            "Re-check",
        ],
    )?;
    assert_eq!(vc2, 0, "{verr2}");
    let v2_val: Value = serde_json::from_str(&v2_json_str)?;
    assert_eq!(v2_val["epistemic"]["state"], "verified");
    assert_eq!(
        v2_val["records"][0]["verification_status"]["state"],
        "superseded"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn daemon_rpc_defaults_discovery_and_noop_sse_suppression() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("daemon-kb");
    std::fs::create_dir_all(&kb_dir)?;
    assert_eq!(
        run_fes(&kb_dir, &["init", ".", "--template", "software"])?.0,
        0
    );

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 100,
        authorizer: None,
    })?;

    // GET /api/v2 exposes rpc_ops
    let disc_raw = format!(
        "GET /api/v2 HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
        daemon.token()
    );
    let (d_code, _, d_body) = http_exchange(&daemon, &disc_raw)?;
    assert_eq!(d_code, 200);
    let d_json: Value = serde_json::from_str(&d_body)?;
    assert!(d_json["rpc_ops"]["queue_ready"].is_object());
    assert!(d_json["rpc_ops"]["create"].is_object());

    // Minimal RPC payloads succeed cleanly
    let (c1, r1) = http_post_rpc(&daemon, &json!({ "op": "queue_ready", "params": {} }))?;
    assert_eq!(c1, 200);
    assert_eq!(r1["ok"], true, "queue_ready failed: {r1}");

    let (c2, r2) = http_post_rpc(
        &daemon,
        &json!({ "op": "create", "params": { "title": "Minimal RPC Note" } }),
    )?;
    assert_eq!(c2, 200);
    assert_eq!(r2["ok"], true, "minimal create failed: {r2}");

    let (c3, r3) = http_post_rpc(
        &daemon,
        &json!({
            "op": "create",
            "params": {
                "entry_type": "backlog_item",
                "id": "rpc-task",
                "title": "RPC Task",
                "fields": { "status": "accepted", "kind": "feature" }
            }
        }),
    )?;
    assert_eq!(c3, 200);
    assert_eq!(r3["ok"], true, "task create failed: {r3}");

    // queue_claim with ttl_secs: null defaults to 1800
    let (c4, r4) = http_post_rpc(
        &daemon,
        &json!({
            "op": "queue_claim",
            "params": { "id": "rpc-task", "worker_id": "w-rpc", "ttl_secs": null }
        }),
    )?;
    assert_eq!(c4, 200);
    assert_eq!(r4["ok"], true, "claim with null ttl failed: {r4}");

    daemon.shutdown();
    Ok(())
}

#[test]
fn noop_release_suppresses_sse_and_migrate_text_shows_summary() {
    // Noop queue_release suppresses lease.changed SSE event
    let noop_req = Request::QueueRelease(QueueReleaseRequest {
        kb: None,
        id: "rpc-task".into(),
        worker_id: None,
        force: false,
    });
    let noop_out = Outcome::Lease(LeaseOutcome {
        library: "l".into(),
        kb: "k".into(),
        id: "rpc-task".into(),
        action: "noop".into(),
        lease: None,
    });
    assert!(event_for_request(&noop_req, &noop_out).is_none());

    let rel_out = Outcome::Lease(LeaseOutcome {
        library: "l".into(),
        kb: "k".into(),
        id: "rpc-task".into(),
        action: "released".into(),
        lease: None,
    });
    assert!(event_for_request(&noop_req, &rel_out).is_some());

    // render_migrate_text surfaces tier3_downgrades and out_of_scope_links
    let mig_txt = render_outcome(
        &Outcome::Migrate(fes2_model::MigrateOutcome {
            source: "/tmp/in".into(),
            output_dir: Some("/tmp/out".into()),
            tier3_downgrades: 3,
            out_of_scope_links: 2,
            ..Default::default()
        }),
        OutputFormat::Text,
    );
    assert!(
        mig_txt.contains("tier3_downgrades=3") && mig_txt.contains("out_of_scope_links=2"),
        "migrate text: {mig_txt}"
    );
}
