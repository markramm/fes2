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

fn init_kb(cwd: &Path, kb_dir: &Path, cache: &Path, name: &str, template: &str) {
    let (c, _, e) = run_fes(
        cwd,
        Some(cache),
        &[],
        &[
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            name,
            "--template",
            template,
        ],
        None,
    );
    assert_eq!(c, 0, "stderr={e}");
}

#[test]
fn conflicting_format_flags_and_invalid_fes2_format_emit_json_on_non_tty() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    init_kb(tmp.path(), &kb_dir, &cache, "fmt", "notes");

    for args in [
        &["query", "--json", "--format", "text"][..],
        &["query", "--json", "--jsonl"][..],
    ] {
        let (code, _, stderr) = run_fes(&kb_dir, Some(&cache), &[], args, None);
        assert_eq!(code, 2, "args={args:?} stderr={stderr}");
        let v: Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(v["error"]["code"], "INVALID_ARGUMENT", "val={v}");
    }

    let (bad_env_c, _, bad_env_e) = run_fes(
        &kb_dir,
        Some(&cache),
        &[("FES2_FORMAT", "bogus")],
        &["query"],
        None,
    );
    assert_eq!(bad_env_c, 2, "stderr={bad_env_e}");
    let v_env: Value = serde_json::from_str(&bad_env_e).unwrap();
    assert_eq!(v_env["error"]["code"], "INVALID_ARGUMENT", "val={v_env}");
}

#[test]
fn has_meta_empty_duplicate_search_term_and_batch_edge_cases() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    init_kb(tmp.path(), &kb_dir, &cache, "hm", "notes");

    assert_eq!(
        run_fes(
            &kb_dir,
            Some(&cache),
            &[],
            &["create", "-t", "note", "--id", "n-1", "--title", "Passable"],
            None
        )
        .0,
        0
    );
    assert_eq!(
        run_fes(
            &kb_dir,
            Some(&cache),
            &[],
            &["meta", "log", "n-1", "--kind", "review", "--note", "ok", "--json"],
            None
        )
        .0,
        0
    );

    // --has-meta "" must fail with exit 2 INVALID_ARGUMENT (not coerce to "any")
    let (c_empty, _, e_empty) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["query", "--has-meta", "", "--json"],
        None,
    );
    assert_eq!(c_empty, 2, "stderr={e_empty}");
    assert_eq!(
        serde_json::from_str::<Value>(&e_empty).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );

    // Repeated --has-meta --has-meta=review fails with exit 2 INVALID_ARGUMENT JSON
    let (c_dup, _, e_dup) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["query", "--has-meta", "--has-meta=review", "--json"],
        None,
    );
    assert_eq!(c_dup, 2, "stderr={e_dup}");
    assert_eq!(
        serde_json::from_str::<Value>(&e_dup).unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );

    // Bare --has-meta followed by non-kind search term searches positional text
    let (c_pass, o_pass, e_pass) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["query", "--has-meta", "Passable", "--json"],
        None,
    );
    assert_eq!(c_pass, 0, "stderr={e_pass}");
    assert_eq!(serde_json::from_str::<Value>(&o_pass).unwrap()["total"], 1);

    // --batch --has-meta not-a-kind reports unknown meta kind (not positional text conflict)
    let (c_bat, _, e_bat) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &["query", "--batch", "--has-meta", "not-a-kind", "--json"],
        Some("Passable\n"),
    );
    assert_eq!(c_bat, 2, "stderr={e_bat}");
    let v_bat: Value = serde_json::from_str(&e_bat).unwrap();
    assert_eq!(v_bat["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        v_bat["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("unknown meta kind"),
        "val={v_bat}"
    );
}

#[test]
fn replace_body_content_file_and_conflict_guards() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    init_kb(tmp.path(), &kb_dir, &cache, "rb", "notes");
    assert_eq!(
        run_fes(
            &kb_dir,
            Some(&cache),
            &[],
            &[
                "create",
                "-t",
                "note",
                "--id",
                "n-1",
                "--title",
                "N1",
                "--body",
                "# Intro\n\nOld.\n"
            ],
            None
        )
        .0,
        0
    );

    let body_file = tmp.path().join("new-body.md");
    std::fs::write(&body_file, "# Intro\n\nFrom content-file.\n").unwrap();
    let (c_cf, o_cf, e_cf) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "patch",
            "n-1",
            "--force",
            "--replace-body",
            "--content-file",
            body_file.to_str().unwrap(),
            "--json",
        ],
        None,
    );
    assert_eq!(c_cf, 0, "stderr={e_cf}");
    assert_eq!(
        serde_json::from_str::<Value>(&o_cf).unwrap()["changed"],
        true
    );

    // Combining --replace-body <FILE> with --content fails with exit 2
    let (c_both_file, _, e_both_file) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "patch",
            "n-1",
            "--force",
            "--replace-body",
            body_file.to_str().unwrap(),
            "--content",
            "x",
            "--json",
        ],
        None,
    );
    assert_eq!(c_both_file, 2, "stderr={e_both_file}");

    // Combining bare --replace-body with --replace-section fails with exit 2
    let (c_both_sec, _, e_both_sec) = run_fes(
        &kb_dir,
        Some(&cache),
        &[],
        &[
            "patch",
            "n-1",
            "--force",
            "--replace-body",
            "--replace-section",
            "Intro",
            "--content",
            "x",
            "--json",
        ],
        None,
    );
    assert_eq!(c_both_sec, 2, "stderr={e_both_sec}");
}

#[test]
fn repeated_list_f_resolves_type_aliases_and_single_writable_kb_and_durable_lease_held() {
    let tmp = TempDir::new().unwrap();
    let ws = tmp.path().join("ws");
    let cache = tmp.path().join("cache");
    let kb_ro = ws.join("ro_kb");
    let kb_rw = ws.join("rw_kb");
    for (name, dir) in [("ro", &kb_ro), ("rw", &kb_rw)] {
        init_kb(tmp.path(), dir, &cache, name, "software");
    }
    // Add alias `feat` for `backlog_item` on rw_kb
    let rw_yaml = std::fs::read_to_string(kb_rw.join("kb.yaml")).unwrap();
    std::fs::write(
        kb_rw.join("kb.yaml"),
        rw_yaml.replace("  backlog_item:", "  backlog_item:\n    aliases: [feat]"),
    )
    .unwrap();
    std::fs::write(
        ws.join(".fes2-library.toml"),
        "library = \"mixed\"\n[kbs]\nro = { path = \"ro_kb\", read_only = true }\nrw = \"rw_kb\"\n",
    )
    .unwrap();

    // Without `-k`, resolves single writable KB (`rw`) and type alias (`feat`) for repeated `-f touches=...`
    let (c_rw, o_rw, e_rw) = run_fes(
        &ws,
        Some(&cache),
        &[],
        &[
            "create",
            "-t",
            "feat",
            "--id",
            "f-1",
            "--title",
            "Alias Test",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "touches=a",
            "-f",
            "touches=b",
            "--json",
        ],
        None,
    );
    assert_eq!(c_rw, 0, "stdout={o_rw} stderr={e_rw}");

    // With explicit `-k rw`, also succeeds
    let (c_k, _, e_k) = run_fes(
        &ws,
        Some(&cache),
        &[],
        &[
            "create",
            "-k",
            "rw",
            "-t",
            "feat",
            "--id",
            "f-2",
            "--title",
            "Explicit KB",
            "-f",
            "kind=feature",
            "-f",
            "status=accepted",
            "-f",
            "touches=x",
            "-f",
            "touches=y",
            "--json",
        ],
        None,
    );
    assert_eq!(c_k, 0, "stderr={e_k}");

    let (_, got_out, _) = run_fes(&ws, Some(&cache), &[], &["get", "f-1", "--json"], None);
    let got: Value = serde_json::from_str(&got_out).unwrap();
    assert_eq!(got["fields"]["touches"], serde_json::json!(["a", "b"]));
    assert_durable_lease_held_suggestion(&ws, &cache, "f-1");
}

fn assert_durable_lease_held_suggestion(ws: &Path, cache: &Path, id: &str) {
    assert_eq!(
        run_fes(
            ws,
            Some(cache),
            &[],
            &[
                "queue",
                "claim",
                id,
                "--worker",
                "dur-alpha",
                "--durable",
                "--json"
            ],
            None
        )
        .0,
        0
    );
    let (c_dur_held, _, e_dur_held) = run_fes(
        ws,
        Some(cache),
        &[],
        &["queue", "claim", id, "--worker", "dur-beta", "--json"],
        None,
    );
    assert_eq!(c_dur_held, 4, "stderr={e_dur_held}");
    let v_dur: Value = serde_json::from_str(&e_dur_held).unwrap();
    assert_eq!(v_dur["error"]["code"], "LEASE_HELD");
    let sug = v_dur["error"]["suggestion"].as_str().unwrap_or("");
    assert!(
        sug.contains("dur-alpha") && sug.contains("--worker dur-alpha"),
        "sug={sug}"
    );
}

#[cfg(unix)]
#[test]
fn batch_and_query_batch_respect_library_mismatch_and_no_daemon_bypass() {
    let tmp = TempDir::new().unwrap();
    let cache = tmp.path().join("cache");
    let ws_a = tmp.path().join("ws-a");
    let kb_a = ws_a.join("kb_a");
    let kb_b = tmp.path().join("kb_b");
    for (name, dir, title) in [("ka", &kb_a, "Alpha Entry"), ("kb", &kb_b, "Beta Entry")] {
        init_kb(tmp.path(), dir, &cache, name, "notes");
        assert_eq!(
            run_fes(
                dir,
                Some(&cache),
                &[],
                &["create", "-t", "note", "--id", name, "--title", title],
                None
            )
            .0,
            0
        );
    }
    std::fs::write(
        ws_a.join(".fes2-library.toml"),
        "library = \"lib-a\"\n[kbs]\nka = \"kb_a\"\n",
    )
    .unwrap();
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"lib-a\"\n[libraries.lib-a]\nka = \"{}\"\n[libraries.lib-b]\nkb = \"{}\"\n",
            kb_a.display(),
            kb_b.display()
        ),
    )
    .unwrap();

    let sock_path = tmp.path().join("lib-a.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: ws_a.clone(),
        cache_dir: Some(cache.clone()),
        bind: "127.0.0.1:0".to_owned(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 150,
        authorizer: None,
    })
    .unwrap();
    let sock_str = sock_path.to_str().unwrap();
    let cfg_str = cfg_path.to_str().unwrap();

    // `fes batch` and `fes query --batch` with FES2_LIBRARY=lib-b fall back to local lib-b on library_mismatch
    let (bc, bout, berr) = run_fes(
        &ws_a,
        Some(&cache),
        &[
            ("FES2_CONFIG", cfg_str),
            ("FES2_DAEMON_SOCKET", sock_str),
            ("FES2_LIBRARY", "lib-b"),
        ],
        &["batch"],
        Some("[\"query\",\"Beta Entry\"]\n"),
    );
    assert_eq!(bc, 0, "stderr={berr}\nstdout={bout}");
    let bline: Value = serde_json::from_str(bout.lines().next().unwrap()).unwrap();
    assert_eq!(bline["result"]["library"], "lib-b");
    assert_eq!(bline["result"]["total"], 1);

    let (qbc, qbout, qberr) = run_fes(
        &ws_a,
        Some(&cache),
        &[
            ("FES2_CONFIG", cfg_str),
            ("FES2_DAEMON_SOCKET", sock_str),
            ("FES2_LIBRARY", "lib-b"),
        ],
        &["query", "--batch", "--json"],
        Some("Beta Entry\n"),
    );
    assert_eq!(qbc, 0, "stderr={qberr}\nstdout={qbout}");
    let qbv: Value = serde_json::from_str(&qbout).unwrap();
    assert_eq!(qbv["results"][0]["result"]["library"], "lib-b");
    assert_eq!(qbv["results"][0]["result"]["total"], 1);

    daemon.shutdown();

    // FES2_NO_DAEMON=1 bypasses broken FES2_DAEMON_SOCKET cleanly
    let broken_str = tmp
        .path()
        .join("broken.sock")
        .to_string_lossy()
        .into_owned();
    let (nc, nout, nerr) = run_fes(
        &ws_a,
        Some(&cache),
        &[("FES2_DAEMON_SOCKET", &broken_str), ("FES2_NO_DAEMON", "1")],
        &["batch"],
        Some("[\"query\",\"Alpha Entry\"]\n"),
    );
    assert_eq!(nc, 0, "stderr={nerr}\nstdout={nout}");
    assert_eq!(
        serde_json::from_str::<Value>(nout.lines().next().unwrap()).unwrap()["result"]["total"],
        1
    );
}
