#![cfg(unix)]

use crate::common;

use common::isolated_command;
use fes2_engine::Engine;
use fes2_model::{CreateRequest, ErrorCode, InitRequest, InitTemplate, Request};
use fes2_surfaces::daemon::{start_daemon, DaemonConfig};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tempfile::TempDir;

type TestResult = Result<(), Box<dyn Error>>;

fn create_note(engine: &Engine, kb: Option<&str>, id: &str, title: &str, body: &str) -> TestResult {
    engine.execute(Request::Create(CreateRequest {
        kb: kb.map(str::to_owned),
        entry_type: "note".into(),
        id: Some(id.into()),
        title: title.into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::new(),
        body: body.into(),
        dry_run: false,
    }))?;
    Ok(())
}

fn seed_two_libraries(root: &Path, cache: &Path) -> Result<(PathBuf, PathBuf), Box<dyn Error>> {
    let ws_a = root.join("ws-a");
    let kb_a = ws_a.join("kb_a");
    let kb_b = root.join("kb_b");

    for (name, dir) in [("ka", &kb_a), ("kb", &kb_b)] {
        Engine::new(dir)
            .with_cache_dir(cache)
            .execute(Request::Init(InitRequest {
                dir: dir.clone(),
                name: Some(name.into()),
                template: InitTemplate::Notes,
            }))?;
    }
    create_note(
        &Engine::new(&kb_a).with_cache_dir(cache),
        None,
        "a-only",
        "Alpha Only",
        "In lib-a.",
    )?;
    create_note(
        &Engine::new(&kb_b).with_cache_dir(cache),
        None,
        "b-only",
        "Beta Only",
        "In lib-b.",
    )?;

    std::fs::write(
        ws_a.join(".fes2-library.toml"),
        "library = \"lib-a\"\n[kbs]\nka = \"kb_a\"\n",
    )?;
    let cfg_path = root.join("config.toml");
    std::fs::write(
        &cfg_path,
        format!(
            "default_library = \"lib-a\"\n\n[libraries.lib-a]\nka = '{}'\n\n[libraries.lib-b]\nkb = '{}'\n",
            kb_a.display(),
            kb_b.display()
        ),
    )?;
    Ok((ws_a, cfg_path))
}

#[test]
fn fes2_library_override_honored_when_daemon_socket_is_set() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let (ws_a, cfg_path) = seed_two_libraries(tmp.path(), &cache)?;

    let sock_path = tmp.path().join("lib-a.sock");
    let daemon = start_daemon(DaemonConfig {
        cwd: ws_a.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: Some(sock_path.clone()),
        token_file: Some(tmp.path().join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    assert_eq!(daemon.library_name(), "lib-a");

    // 1. Direct Unix wire check: library_override="lib-b" returns library_mismatch: true.
    let mut ustream = UnixStream::connect(&sock_path)?;
    ustream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let wire = json!({
        "cwd": ws_a,
        "library_override": "lib-b",
        "request": { "op": "health" }
    })
    .to_string();
    writeln!(ustream, "{wire}")?;
    ustream.flush()?;
    let mut resp_line = String::new();
    BufReader::new(ustream).read_line(&mut resp_line)?;
    let resp_val: Value = serde_json::from_str(&resp_line)?;
    assert_eq!(resp_val["library_mismatch"], true, "resp={resp_val}");

    // 2. CLI with FES2_DAEMON_SOCKET=<lib-a sock> AND FES2_LIBRARY=lib-b routes to lib-b locally.
    let out_b = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", &ws_a.to_string_lossy(), "query", "--json"])
        .env("FES2_CONFIG", &cfg_path)
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_DAEMON_SOCKET", &sock_path)
        .env("FES2_LIBRARY", "lib-b")
        .output()?;
    assert!(
        out_b.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out_b.stderr)
    );
    let val_b: Value = serde_json::from_slice(&out_b.stdout)?;
    assert_eq!(val_b["library"], "lib-b", "val_b={val_b}");
    let hits_b = val_b["hits"].as_array().ok_or("missing hits array")?;
    assert!(hits_b.iter().any(|h| h["id"] == "b-only"));
    assert!(!hits_b.iter().any(|h| h["id"] == "a-only"));

    // 3. CLI with FES2_LIBRARY=lib-a still serves lib-a.
    let out_a = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", &ws_a.to_string_lossy(), "query", "--json"])
        .env("FES2_CONFIG", &cfg_path)
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_DAEMON_SOCKET", &sock_path)
        .env("FES2_LIBRARY", "lib-a")
        .output()?;
    assert!(out_a.status.success());
    let val_a: Value = serde_json::from_slice(&out_a.stdout)?;
    assert_eq!(val_a["library"], "lib-a", "val_a={val_a}");
    let hits_a = val_a["hits"].as_array().ok_or("missing hits array")?;
    assert!(hits_a.iter().any(|h| h["id"] == "a-only"));

    daemon.shutdown();
    Ok(())
}

#[test]
fn daemon_token_file_hardening_rejects_unset_env_and_symlink_parent() -> TestResult {
    let tmp = TempDir::new()?;
    let kb_dir = tmp.path().join("kb");
    let cache = tmp.path().join("cache");
    Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("tok".into()),
            template: InitTemplate::Notes,
        }))?;

    // 1. Unset FES2_STATE_DIR / XDG_STATE_HOME / HOME -> fail closed (no /tmp/fes2-serve.token).
    let out = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args([
            "-C",
            &kb_dir.to_string_lossy(),
            "serve",
            "--bind",
            "127.0.0.1:0",
        ])
        .env("FES2_CACHE_DIR", &cache)
        .env_remove("FES2_STATE_DIR")
        .env_remove("XDG_STATE_HOME")
        .env_remove("HOME")
        .output()?;
    assert_eq!(
        out.status.code(),
        Some(3),
        "expected IoError exit code 3, stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("FES2_STATE_DIR") && stderr.contains("--token-file"),
        "expected actionable suggestion naming FES2_STATE_DIR and --token-file, got: {stderr}"
    );

    // 2. Symlinked parent directory rejected with ErrorCode::IoError (both new and existing token).
    let real_dir = tmp.path().join("real-tok-dir");
    std::fs::create_dir_all(&real_dir)?;
    let sym_dir = tmp.path().join("sym-tok-dir");
    std::os::unix::fs::symlink(&real_dir, &sym_dir)?;
    let err_new = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(sym_dir.join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .err()
    .ok_or("expected symlink parent dir to fail")?;
    assert_eq!(err_new.code, ErrorCode::IoError);
    assert!(!real_dir.join("serve.token").exists());

    std::fs::write(real_dir.join("serve.token"), "existing-token-value\n")?;
    let err_existing = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(sym_dir.join("serve.token")),
        sync_interval_ms: 200,
        authorizer: None,
    })
    .err()
    .ok_or("expected symlink parent dir with existing token to fail")?;
    assert_eq!(err_existing.code, ErrorCode::IoError);

    // 3. Newly created nested parent dir gets 0700, token gets 0600, loose 0644 gets tightened.
    let nested_tok = tmp.path().join("fresh/state/serve.token");
    let daemon = start_daemon(DaemonConfig {
        cwd: kb_dir.clone(),
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(nested_tok.clone()),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let parent_mode = std::fs::symlink_metadata(nested_tok.parent().ok_or("no parent")?)?
        .permissions()
        .mode()
        & 0o777;
    let file_mode = std::fs::symlink_metadata(&nested_tok)?.permissions().mode() & 0o777;
    assert_eq!(parent_mode, 0o700);
    assert_eq!(file_mode, 0o600);
    daemon.shutdown();

    std::fs::set_permissions(&nested_tok, std::fs::Permissions::from_mode(0o644))?;
    let daemon2 = start_daemon(DaemonConfig {
        cwd: kb_dir,
        cache_dir: Some(tmp.path().join("cache")),
        bind: "127.0.0.1:0".into(),
        socket: None,
        token_file: Some(nested_tok.clone()),
        sync_interval_ms: 200,
        authorizer: None,
    })?;
    let tightened = std::fs::symlink_metadata(&nested_tok)?.permissions().mode() & 0o777;
    assert_eq!(tightened, 0o600);
    daemon2.shutdown();
    Ok(())
}

#[test]
fn fes_batch_syncs_per_step_for_multi_kb_and_external_edits() -> TestResult {
    let tmp = TempDir::new()?;
    let cache = tmp.path().join("cache");
    let engine = Engine::new(tmp.path()).with_cache_dir(&cache);
    for name in ["alpha", "beta"] {
        engine.execute(Request::Init(InitRequest {
            dir: tmp.path().join(name),
            name: Some(name.into()),
            template: InitTemplate::Notes,
        }))?;
    }
    std::fs::write(
        tmp.path().join(".fes2-library.toml"),
        "library = \"batch-sync\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )?;
    create_note(&engine, Some("alpha"), "a-1", "Alpha Initial", "Alpha.")?;
    create_note(&engine, Some("beta"), "b-1", "Beta Initial", "Beta.")?;

    let mut child = isolated_command(env!("CARGO_BIN_EXE_fes"))
        .args(["-C", &tmp.path().to_string_lossy(), "batch"])
        .env("FES2_CACHE_DIR", &cache)
        .env("FES2_NO_DAEMON", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().ok_or("missing stdin")?;
    let mut stdout = BufReader::new(child.stdout.take().ok_or("missing stdout")?);

    // Step 1: query alpha (opens warm session).
    writeln!(stdin, "[\"query\", \"-k\", \"alpha\"]")?;
    stdin.flush()?;
    let mut line1 = String::new();
    stdout.read_line(&mut line1)?;
    let r1: Value = serde_json::from_str(&line1)?;
    assert_eq!(r1["ok"], true, "step 1: {r1}");

    // External edits arrive on disk WHILE the batch session is still running.
    std::fs::write(
        tmp.path().join("beta/notes/b-live.md"),
        "---\nid: b-live\ntitle: Beta Live Edit\ntype: note\n---\nArrived mid-batch.\n",
    )?;
    let a1_path = tmp.path().join("alpha/notes/a-1.md");
    let raw_a1 = std::fs::read_to_string(&a1_path)?;
    std::fs::write(
        &a1_path,
        raw_a1.replace("Alpha Initial", "Alpha Updated Live"),
    )?;

    // Step 2: get newly arrived external file in beta.
    writeln!(stdin, "[\"get\", \"beta:b-live\"]")?;
    stdin.flush()?;
    let mut line2 = String::new();
    stdout.read_line(&mut line2)?;
    let r2: Value = serde_json::from_str(&line2)?;
    assert_eq!(r2["ok"], true, "step 2: {r2}");
    assert_eq!(r2["result"]["title"], "Beta Live Edit");

    // Step 3: query updated title in alpha.
    writeln!(stdin, "[\"query\", \"-k\", \"alpha\", \"Updated Live\"]")?;
    stdin.flush()?;
    let mut line3 = String::new();
    stdout.read_line(&mut line3)?;
    let r3: Value = serde_json::from_str(&line3)?;
    assert_eq!(r3["ok"], true, "step 3: {r3}");
    let hits3 = r3["result"]["hits"].as_array().ok_or("missing hits")?;
    assert!(
        hits3.iter().any(|h| h["id"] == "a-1"),
        "expected refreshed a-1 hit: {r3}"
    );

    drop(stdin);
    let status = child.wait()?;
    assert!(status.success(), "batch exited with {status:?}");
    Ok(())
}
