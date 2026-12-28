#![allow(clippy::expect_used, clippy::unwrap_used)]

//! A command must not report success when the caller did not get what it asked for:
//! a write a silent daemon may still apply, a `-C` dropped inside `fes batch`, output that could
//! not be written.

use crate::common::Fes;
use serde_json::Value;
use std::path::Path;
use tempfile::TempDir;

fn init_notes_kb(tmp: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let kb = tmp.join("kb");
    let cache = tmp.join("cache");
    let (code, _, err) = Fes::at(tmp, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["init", kb.to_str().unwrap(), "--template", "notes"])
        .text();
    assert_eq!(code, 0, "init: {err}");
    let (code, _, err) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args([
            "create", "-t", "note", "--id", "n-1", "--title", "One", "-b", "Body.",
        ])
        .text();
    assert_eq!(code, 0, "create: {err}");
    (kb, cache)
}

#[test]
fn batch_line_with_cwd_flag_is_refused_and_writes_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = init_notes_kb(tmp.path());
    let line = r#"["-C","/nonexistent","create","-t","note","--id","zz1","--title","Wrong place","-b","x"]"#;
    let (code, stdout, stderr) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["batch"])
        .stdin(Some(&format!("{line}\n")))
        .text();
    let step: Value = serde_json::from_str(stdout.trim()).expect("one JSON step");
    assert_eq!(step["ok"], false, "{stdout} / {stderr}");
    assert_eq!(step["error"]["code"], "INVALID_ARGUMENT");
    assert!(step["error"]["message"]
        .as_str()
        .unwrap()
        .contains("-C/--cwd"));
    assert_eq!(code, 2);
    assert!(
        !kb.join("notes/zz1.md").exists(),
        "the step wrote to the outer KB"
    );

    // Output flags are accepted: each step's result is JSON whatever they say.
    let (code, stdout, stderr) = Fes::at(&kb, &cache)
        .env("FES2_NO_DAEMON", "1")
        .args(["batch"])
        .stdin(Some("[\"--json\",\"get\",\"n-1\"]\n"))
        .text();
    let step: Value = serde_json::from_str(stdout.trim()).expect("one JSON step");
    assert_eq!(
        (code, &step["ok"]),
        (0, &Value::Bool(true)),
        "{stdout} / {stderr}"
    );
}

#[cfg(unix)]
mod silent_daemon {
    use super::*;
    use fes2_surfaces::daemon_registry::{register_daemon, DaemonRegistryEntry};
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    /// A registered daemon that reads each request and closes the connection without answering.
    fn start_silent_daemon(tmp: &Path, kb: &Path) -> std::path::PathBuf {
        let state = tmp.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let sock = tmp.join("silent.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                let _ = BufReader::new(stream).read_line(&mut line);
            }
        });
        register_daemon(
            &state.join("daemons.json"),
            DaemonRegistryEntry {
                library: "default".to_owned(),
                cwd: kb.to_string_lossy().into_owned(),
                pid: std::process::id(),
                http_addr: "127.0.0.1:1".to_owned(),
                socket_path: Some(sock.to_string_lossy().into_owned()),
                token_file: None,
                started_at: "2026-01-01T00:00:00Z".to_owned(),
                fes_version: None,
            },
        )
        .unwrap();
        state
    }

    #[test]
    fn write_sent_to_a_silent_daemon_is_not_run_again_locally() {
        let tmp = TempDir::new().unwrap();
        let (kb, cache) = init_notes_kb(tmp.path());
        let state = start_silent_daemon(tmp.path(), &kb);
        let state_env = [
            ("FES2_STATE_DIR", state.to_str().unwrap()),
            ("FES2_FORMAT", "json"),
        ];

        let (code, err_json, stderr) = Fes::at(&kb, &cache)
            .envs(&state_env)
            .args([
                "meta",
                "log",
                "n-1",
                "--kind",
                "comment",
                "--note",
                "once-only",
            ])
            .json();
        assert_eq!(code, 3, "{err_json} / {stderr}");
        assert_eq!(err_json["error"]["code"], "IO_ERROR");
        assert_eq!(err_json["error"]["retryable"], false);
        let message = err_json["error"]["message"].as_str().unwrap();
        assert!(message.contains("may have applied this write"), "{message}");

        let (code, listed, stderr) = Fes::at(&kb, &cache)
            .envs(&state_env)
            .args(["--no-daemon", "meta", "list", "n-1"])
            .json();
        assert_eq!(code, 0, "{stderr}");
        assert!(
            !listed.to_string().contains("once-only"),
            "the CLI wrote the record itself: {listed}"
        );
    }

    #[test]
    fn read_sent_to_a_silent_daemon_still_falls_back_to_a_local_run() {
        let tmp = TempDir::new().unwrap();
        let (kb, cache) = init_notes_kb(tmp.path());
        let state = start_silent_daemon(tmp.path(), &kb);
        let (code, got, stderr) = Fes::at(&kb, &cache)
            .envs(&[
                ("FES2_STATE_DIR", state.to_str().unwrap()),
                ("FES2_FORMAT", "json"),
            ])
            .args(["get", "n-1"])
            .json();
        assert_eq!(code, 0, "{got} / {stderr}");
        assert!(got.to_string().contains("\"n-1\""), "{got}");
    }
}

/// Stdout is a full, non-blocking socket: every write fails, as it would on a full disk.
#[cfg(unix)]
#[test]
fn output_that_cannot_be_written_is_an_error_not_exit_zero() {
    use crate::common::isolated_command;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let tmp = TempDir::new().unwrap();
    let (kb, cache) = init_notes_kb(tmp.path());
    let (mut full, _peer) = UnixStream::pair().unwrap();
    full.set_nonblocking(true).unwrap();
    while full.write(&[b'x'; 65536]).is_ok() {}

    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", kb.to_str().unwrap(), "get", "n-1", "--json"])
        .env("FES2_CACHE_DIR", &cache)
        .env("HOME", cache.join("test-home"))
        .env("FES2_NO_DAEMON", "1")
        .stdin(std::process::Stdio::null())
        .stdout(OwnedFd::from(full))
        .stderr(std::process::Stdio::piped())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(3), "{stderr}");
    let err: Value = serde_json::from_str(stderr.trim()).expect("JSON error on stderr");
    assert_eq!(err["error"]["code"], "IO_ERROR");
    let message = err["error"]["message"].as_str().unwrap();
    assert!(message.contains("failed writing output"), "{message}");
}
