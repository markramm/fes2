#![allow(clippy::unwrap_used)]

#[cfg(unix)]
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(
    cwd: &Path,
    cache_dir: Option<&Path>,
    envs: &[(&str, &str)],
    args: &[&str],
    stdin_data: Option<&str>,
) -> (i32, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_fes"));
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .env_remove("FES2_CONFIG")
        .env_remove("FES2_LIBRARY")
        .env_remove("FES2_DAEMON_SOCKET")
        .env_remove("FES2_NO_DAEMON")
        .env_remove("FES2_FORMAT")
        .env_remove("FES2_CACHE_DIR");
    if let Some(cache) = cache_dir {
        cmd.env("FES2_CACHE_DIR", cache);
    }
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(data) = stdin_data {
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn setup_software_kb(tmp: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    let (c, _, e) = run_fes(
        tmp.path(),
        Some(&cache),
        &[],
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "eng",
            "--template",
            "software",
        ],
        None,
    );
    assert_eq!(c, 0, "init stderr: {e}");
    (kb_dir, cache)
}

#[test]
fn clap_parse_failures_emit_canonical_json_when_json_or_non_tty() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);

    for args in [
        &["query", "--bad-flag", "--json"][..],
        &["query", "--bad-flag", "--jsonl"][..],
        &["query", "--bad-flag", "--format", "json"][..],
        &["query", "--bad-flag"][..], // piped stdout defaults to JSON
    ] {
        let (code, stdout, stderr) = run_fes(&kb_dir, Some(&cache), &[], args, None);
        assert_eq!(code, 2, "args={args:?} stdout={stdout} stderr={stderr}");
        let v: Value = serde_json::from_str(&stderr).unwrap_or_else(|e| {
            panic!("expected valid JSON on stderr for {args:?}: {e}\nstderr={stderr}")
        });
        assert_eq!(v["error"]["code"], "INVALID_ARGUMENT", "val={v}");
        assert_eq!(v["error"]["retryable"], false, "val={v}");
        assert!(
            v["error"]["message"]
                .as_str()
                .is_some_and(|m| m.contains("--bad-flag")),
            "val={v}"
        );
    }

    // FES2_FORMAT=json also emits canonical JSON on Clap error
    let (c_env, _, e_env) = run_fes(
        &kb_dir,
        Some(&cache),
        &[("FES2_FORMAT", "json")],
        &["query", "--bad-flag"],
        None,
    );
    assert_eq!(c_env, 2);
    let v_env: Value = serde_json::from_str(&e_env).unwrap();
    assert_eq!(v_env["error"]["code"], "INVALID_ARGUMENT");

    // Explicit human format suppresses JSON Clap error even when stdout is piped
    for fmt in ["text", "markdown", "yaml", "ids"] {
        let (c_hum, _, e_hum) = run_fes(
            &kb_dir,
            Some(&cache),
            &[],
            &["query", "--bad-flag", "--format", fmt],
            None,
        );
        assert_eq!(c_hum, 2);
        assert!(
            serde_json::from_str::<Value>(&e_hum).is_err(),
            "fmt={fmt} should emit human Clap stderr prose, got: {e_hum}"
        );
    }

    // --help and --version still exit 0 cleanly without JSON error
    for args in [
        &["--help", "--json"][..],
        &["query", "--help", "--json"][..],
        &["--version", "--json"][..],
    ] {
        let (code, stdout, stderr) = run_fes(&kb_dir, Some(&cache), &[], args, None);
        assert_eq!(code, 0, "args={args:?} stderr={stderr}");
        assert!(!stdout.trim().is_empty());
    }
}

#[test]
fn lint_exit_5_separates_findings_from_domain_refusal_exit_1() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);

    let (c_create, _, e_create) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "note",
            "--id",
            "broken-1",
            "--title",
            "Broken Link",
            "--body",
            "Refers to [[nonexistent-target]].\n",
        ],
        None,
    );
    assert_eq!(c_create, 0, "create stderr: {e_create}");

    let (c_lint, out_lint, _) = run_fes(&kb_dir, Some(&cache), &[], &["lint", "--json"], None);
    assert_eq!(c_lint, 5);
    let lint_val: Value = serde_json::from_str(&out_lint).unwrap();
    assert!(lint_val["error_count"].as_u64().unwrap() >= 1);

    let (c_missing, _, err_missing) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["get", "nonexistent-target", "--json"],
        None,
    );
    assert_eq!(c_missing, 1);
    let miss_val: Value = serde_json::from_str(&err_missing).unwrap();
    assert_eq!(miss_val["error"]["code"], "NOT_FOUND");
}

#[test]
fn repeated_list_f_accumulates_and_scalar_rejects() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);

    // Duplicate scalar field (kind) still fails with exit 2 INVALID_ARGUMENT
    let (c_bad, _, e_bad) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "t-bad",
            "--title",
            "Bad Dup Scalar",
            "-f",
            "kind=feature",
            "-f",
            "kind=bug",
        ],
        None,
    );
    assert_eq!(c_bad, 2, "stderr: {e_bad}");
    assert_eq!(
        serde_json::from_str::<Value>(&e_bad).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );

    // Repeated -f on declared ref_list/list fields (touches, tags) accumulates array
    let (c_ok, _out_ok, e_ok) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "t-erg",
            "--title",
            "Ergonomics Task",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "touches=fes2-surfaces",
            "-f",
            "touches=fes2-engine",
            "-f",
            "tags=cli",
            "-f",
            "tags=ux",
            "--body",
            "Initial body.\n",
        ],
        None,
    );
    assert_eq!(c_ok, 0, "stderr: {e_ok}");

    let (_, get_out, _) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["get", "t-erg", "--json"],
        None,
    );
    let got: Value = serde_json::from_str(&get_out).unwrap();
    assert_eq!(
        got["fields"]["touches"],
        serde_json::json!(["fes2-surfaces", "fes2-engine"])
    );
    assert_eq!(got["fields"]["tags"], serde_json::json!(["cli", "ux"]));
}

#[test]
fn replace_body_accepts_inline_content_and_note_alias() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);
    let (c_ok, _, e_ok) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n-rb",
            "--title",
            "Replace Body Target",
            "--body",
            "Initial body.\n",
        ],
        None,
    );
    assert_eq!(c_ok, 0, "stderr: {e_ok}");

    let (c_rb, out_rb, e_rb) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "patch",
            "n-rb",
            "--force",
            "--replace-body",
            "--content",
            "Updated body inline.\n",
            "--note",
            "Inline replace body",
            "--json",
        ],
        None,
    );
    assert_eq!(c_rb, 0, "stderr: {e_rb}");
    assert_eq!(
        serde_json::from_str::<Value>(&out_rb).unwrap()["changed"],
        true
    );

    // Bare --replace-body without --content/--content-file fails with INVALID_ARGUMENT (exit 2)
    let (c_rb_empty, _, e_rb_empty) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["patch", "n-rb", "--force", "--replace-body", "--json"],
        None,
    );
    assert_eq!(c_rb_empty, 2, "stderr: {e_rb_empty}");
    assert_eq!(
        serde_json::from_str::<Value>(&e_rb_empty).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );
}

#[test]
fn actor_note_to_and_lease_held_worker_suggestion() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);
    let (c_ok, _, e_ok) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "backlog_item",
            "--id",
            "t-q",
            "--title",
            "Queue Ergonomics",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
        ],
        None,
    );
    assert_eq!(c_ok, 0, "stderr: {e_ok}");

    let (c_cl, out_cl, e_cl) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["orient", "t-q", "--worker", "worker-alpha", "--json"],
        None,
    );
    assert_eq!(c_cl, 0, "stderr: {e_cl}");
    assert_eq!(
        serde_json::from_str::<Value>(&out_cl).unwrap()["lease"]["worker_id"],
        "worker-alpha"
    );

    let (c_held, _, e_held) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["queue", "claim", "t-q", "--actor", "worker-beta", "--json"],
        None,
    );
    assert_eq!(c_held, 4, "stderr: {e_held}");
    let v_held: Value = serde_json::from_str(&e_held).unwrap();
    assert_eq!(v_held["error"]["code"], "LEASE_HELD");
    let sug = v_held["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        sug.contains("worker-alpha") && sug.contains("--worker worker-alpha"),
        "expected active holder and --worker flag in suggestion: {sug}"
    );

    // queue transition: missing target and conflicting target both fail with exit 2
    let (c_no_to, _, _) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["queue", "transition", "t-q", "--json"],
        None,
    );
    assert_eq!(c_no_to, 2);

    let (c_conf_to, _, _) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "queue",
            "transition",
            "t-q",
            "in_progress",
            "--to",
            "done",
            "--json",
        ],
        None,
    );
    assert_eq!(c_conf_to, 2);

    // queue transition --to <state> --actor <holder> --note <rationale>
    let (c_tr, _, e_tr) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "queue",
            "transition",
            "t-q",
            "--to",
            "in_progress",
            "--actor",
            "worker-alpha",
            "--note",
            "Starting work",
            "--json",
        ],
        None,
    );
    assert_eq!(c_tr, 0, "stderr: {e_tr}");
}

#[test]
fn has_meta_space_or_equals_and_pulse_since_relative_duration() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);
    let (c_ok, _, e_ok) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "note",
            "--id",
            "n-meta",
            "--title",
            "Meta Target",
        ],
        None,
    );
    assert_eq!(c_ok, 0, "stderr: {e_ok}");

    let (c_log, _, e_log) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "meta",
            "log",
            "n-meta",
            "--kind",
            "review",
            "--actor",
            "rev-1",
            "--reason",
            "Looks solid",
            "--json",
        ],
        None,
    );
    assert_eq!(c_log, 0, "stderr: {e_log}");

    for q_args in [
        &["query", "--has-meta"][..],
        &["query", "--has-meta", "--json"][..],
        &["query", "--has-meta", "review", "--json"][..],
        &["query", "--has-meta=review", "--json"][..],
    ] {
        let (qc, qout, qerr) = run_fes(&kb_dir, Some(&cache), &[], q_args, None);
        assert_eq!(qc, 0, "args={q_args:?} stderr={qerr}");
        let qv: Value = serde_json::from_str(&qout).unwrap();
        assert_eq!(qv["total"], 1, "args={q_args:?} qv={qv}");
        assert_eq!(qv["hits"][0]["id"], "n-meta");
    }

    for dur in ["15m", "7d"] {
        let (pc, pout, perr) = run_fes(
            &kb_dir,
            Some(&cache),
            &[],
            &["queue", "pulse", "--since", dur, "--json"],
            None,
        );
        assert_eq!(pc, 0, "since={dur} stderr={perr}");
        let pv: Value = serde_json::from_str(&pout).unwrap();
        assert!(!pv["recent_meta"].as_array().unwrap().is_empty());
    }
}

#[cfg(unix)]
#[test]
fn fes_batch_and_query_batch_route_via_daemon_and_fail_loudly_on_broken_socket() {
    let tmp = TempDir::new().unwrap();
    let (kb_dir, cache) = setup_software_kb(&tmp);
    let sock_path = tmp.path().join("daemon.sock");

    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".to_owned(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let sock_str = sock_path.to_str().unwrap();

    // Run `fes batch` with FES2_DENY_DEFAULT_CACHE=1 and NO FES2_CACHE_DIR:
    // proves steps execute purely over the daemon socket without opening a local engine/cache.
    let batch_input = concat!(
        "[\"create\",\"-t\",\"note\",\"--id\",\"b-1\",\"--title\",\"Batch Daemon\",\"--body\",\"Via daemon.\"]\n",
        "[\"query\",\"Batch Daemon\"]\n",
        "[\"get\",\"b-1\"]\n",
    );
    let (bc, bout, berr) = run_fes(
        &kb_dir,
        None,
        &[
            ("FES2_DAEMON_SOCKET", sock_str),
            ("FES2_DENY_DEFAULT_CACHE", "1"),
        ],
        &["batch"],
        Some(batch_input),
    );
    assert_eq!(bc, 0, "batch stderr={berr}\nstdout={bout}");
    let lines: Vec<Value> = bout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["ok"], true);
    assert_eq!(lines[1]["result"]["total"], 1);
    assert_eq!(lines[2]["result"]["title"], "Batch Daemon");

    // Run `fes query --batch` with FES2_DENY_DEFAULT_CACHE=1 and NO FES2_CACHE_DIR.
    let (qbc, qbout, qberr) = run_fes(
        &kb_dir,
        None,
        &[
            ("FES2_DAEMON_SOCKET", sock_str),
            ("FES2_DENY_DEFAULT_CACHE", "1"),
        ],
        &["query", "--batch", "--json"],
        Some("Batch Daemon\n"),
    );
    assert_eq!(qbc, 0, "query --batch stderr={qberr}\nstdout={qbout}");
    let qbv: Value = serde_json::from_str(&qbout).unwrap();
    assert_eq!(qbv["count"], 1);
    assert_eq!(qbv["results"][0]["ok"], true);
    assert_eq!(qbv["results"][0]["result"]["total"], 1);

    daemon.shutdown();

    // Unconnectable/missing socket must fail loudly (exit 3, IO_ERROR) across single, batch, and query --batch
    let broken_sock = tmp.path().join("missing.sock");
    let broken_str = broken_sock.to_str().unwrap();

    let (sc, _, serr) = run_fes(
        &kb_dir,
        Some(&cache),
        &[("FES2_DAEMON_SOCKET", broken_str)],
        &["query", "--json"],
        None,
    );
    assert_eq!(sc, 3, "stderr={serr}");
    assert_eq!(
        serde_json::from_str::<Value>(&serr).unwrap()["error"]["code"],
        "IO_ERROR"
    );

    let (bbc, bbout, bberr) = run_fes(
        &kb_dir,
        Some(&cache),
        &[("FES2_DAEMON_SOCKET", broken_str)],
        &["batch"],
        Some("[\"health\"]\n"),
    );
    assert_eq!(bbc, 3, "stdout={bbout} stderr={bberr}");
    let bb_line: Value = serde_json::from_str(bbout.lines().next().unwrap()).unwrap();
    assert_eq!(bb_line["ok"], false);
    assert_eq!(bb_line["error"]["code"], "IO_ERROR");

    let (qbbc, qbbout, qbberr) = run_fes(
        &kb_dir,
        Some(&cache),
        &[("FES2_DAEMON_SOCKET", broken_str)],
        &["query", "--batch", "--json"],
        Some("Batch Daemon\n"),
    );
    assert_eq!(qbbc, 3, "stdout={qbbout} stderr={qbberr}");
    let qbbv: Value = serde_json::from_str(&qbbout).unwrap();
    assert_eq!(qbbv["results"][0]["ok"], false);
    assert_eq!(qbbv["results"][0]["error"]["code"], "IO_ERROR");
}
