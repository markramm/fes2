#![allow(clippy::unwrap_used)]

use crate::common;

use common::TestCache;
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};
use tempfile::TempDir;

fn run_fes(cache: &TestCache, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let out = cache
        .fes_command(env!("CARGO_BIN_EXE_fes"), cwd)
        .args(args)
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
}

fn run_fes_json(cache: &TestCache, cwd: &Path, args: &[&str]) -> Value {
    let (code, stdout, stderr) = run_fes(cache, cwd, args);
    assert_eq!(code, 0, "args={args:?} stderr={stderr}");
    serde_json::from_str(&stdout).unwrap()
}

#[test]
fn cache_gc_reclaims_only_orphaned_kb_dbs_preserving_live_and_leases() {
    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let live_kb = tmp.path().join("live-kb");
    let dead_kb = tmp.path().join("dead-kb");

    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            live_kb.to_str().unwrap(),
            "--name",
            "live",
        ],
    );
    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            dead_kb.to_str().unwrap(),
            "--name",
            "dead",
        ],
    );
    run_fes_json(
        &cache,
        &live_kb,
        &[
            "--json", "create", "--id", "l-1", "--title", "Live", "--body", "Alive.",
        ],
    );
    run_fes_json(
        &cache,
        &dead_kb,
        &[
            "--json", "create", "--id", "d-1", "--title", "Dead", "--body", "Gone.",
        ],
    );

    let live_health = run_fes_json(&cache, &live_kb, &["--json", "health"]);
    let dead_health = run_fes_json(&cache, &dead_kb, &["--json", "health"]);
    let live_db = std::path::PathBuf::from(live_health["cache_db_path"].as_str().unwrap());
    let dead_db = std::path::PathBuf::from(dead_health["cache_db_path"].as_str().unwrap());
    assert!(live_db.is_file());
    assert!(dead_db.is_file());

    // Plant companion WAL/SHM on dead DB, plus leases.db and an unrelated foreign .db
    let dead_name = dead_db.file_name().unwrap().to_str().unwrap();
    let dead_wal = cache.path().join(format!("{dead_name}-wal"));
    let dead_shm = cache.path().join(format!("{dead_name}-shm"));
    std::fs::write(&dead_wal, b"fake-wal-bytes").unwrap();
    std::fs::write(&dead_shm, b"fake-shm-bytes").unwrap();
    let leases_db = cache.path().join("leases.db");
    std::fs::write(&leases_db, b"leases-placeholder").unwrap();
    let foreign_db = cache.path().join("unrelated.db");
    std::fs::write(&foreign_db, b"not-a-fes2-db").unwrap();

    std::fs::remove_dir_all(&dead_kb).unwrap();

    let dry = run_fes_json(&cache, &live_kb, &["--json", "cache", "gc", "--dry-run"]);
    assert_eq!(dry["dry_run"], true);
    assert_eq!(dry["scanned_dbs"], 2);
    assert_eq!(dry["kept_dbs"], 1);
    assert_eq!(dry["removed_dbs"], 1);
    assert_eq!(dry["removed_files"], 3);
    assert!(dry["reclaimed_bytes"].as_u64().unwrap() > 0);
    assert!(dead_db.is_file() && dead_wal.is_file());

    let real = run_fes_json(&cache, &live_kb, &["--json", "cache", "gc"]);
    assert_eq!(real["dry_run"], false);
    assert_eq!(real["scanned_dbs"], 2);
    assert_eq!(real["kept_dbs"], 1);
    assert_eq!(real["removed_dbs"], 1);
    assert_eq!(real["removed_files"], 3);
    assert!(!dead_db.exists() && !dead_wal.exists() && !dead_shm.exists());
    assert!(live_db.is_file() && leases_db.is_file() && foreign_db.is_file());

    let (code, txt, stderr) = run_fes(&cache, &live_kb, &["--format", "text", "cache", "gc"]);
    assert_eq!(code, 0, "stderr={stderr}");
    assert!(txt.contains("removed=0"), "unexpected text: {txt}");
}

#[test]
fn deny_default_cache_guard_refuses_home_and_xdg_fallback() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let fake_home = tmp.path().join("home");
    let fake_xdg = tmp.path().join("xdg");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::create_dir_all(&fake_home).unwrap();
    std::fs::create_dir_all(&fake_xdg).unwrap();
    std::fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: guard-kb\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_fes"))
        .arg("-C")
        .arg(&kb_dir)
        .args(["--json", "health"])
        .env("FES2_DENY_DEFAULT_CACHE", "1")
        .env("HOME", &fake_home)
        .env("XDG_CACHE_HOME", &fake_xdg)
        .env("FES2_NO_DAEMON", "1")
        .env_remove("FES2_CACHE_DIR")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let err: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(err["error"]["code"], "IO_ERROR");
    assert!(err["error"]["message"]
        .as_str()
        .unwrap()
        .contains("FES2_DENY_DEFAULT_CACHE"));
    assert!(!fake_home.join(".cache").join("fes2").exists());
    assert!(!fake_xdg.join("fes2").exists());
}

#[cfg(unix)]
#[test]
fn cache_gc_keeps_db_when_kb_root_is_permission_denied() {
    use std::os::unix::fs::PermissionsExt;

    struct ChmodRestore {
        path: std::path::PathBuf,
        mode: u32,
    }
    impl Drop for ChmodRestore {
        fn drop(&mut self) {
            let _ =
                std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.mode));
        }
    }

    let tmp = TempDir::new().unwrap();
    let cache = TestCache::new();
    let sealed_parent = tmp.path().join("sealed");
    let kb_dir = sealed_parent.join("sealed-kb-dir");
    let host_kb = tmp.path().join("host-kb");
    std::fs::create_dir_all(&sealed_parent).unwrap();

    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            kb_dir.to_str().unwrap(),
            "--name",
            "perm-kb",
        ],
    );
    run_fes_json(
        &cache,
        tmp.path(),
        &[
            "--json",
            "init",
            host_kb.to_str().unwrap(),
            "--name",
            "host-kb",
        ],
    );
    run_fes_json(
        &cache,
        &kb_dir,
        &[
            "--json", "create", "--id", "p-1", "--title", "Secret", "--body", "Indexed.",
        ],
    );
    let health = run_fes_json(&cache, &kb_dir, &["--json", "health"]);
    let perm_db = std::path::PathBuf::from(health["cache_db_path"].as_str().unwrap());
    assert!(perm_db.is_file());

    // Seal both kb_dir and its parent directory with 000 so stat(kb_dir) yields PermissionDenied.
    let _restore_kb = ChmodRestore {
        path: kb_dir.clone(),
        mode: 0o755,
    };
    let _restore_parent = ChmodRestore {
        path: sealed_parent.clone(),
        mode: 0o755,
    };
    std::fs::set_permissions(&kb_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    std::fs::set_permissions(&sealed_parent, std::fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(
        std::fs::metadata(&kb_dir).unwrap_err().kind(),
        std::io::ErrorKind::PermissionDenied
    );

    let gc = run_fes_json(&cache, &host_kb, &["--json", "cache", "gc"]);
    assert_eq!(
        gc["removed_dbs"], 0,
        "gc must keep PermissionDenied KB DB: {gc}"
    );
    assert_eq!(gc["scanned_dbs"], 1, "gc={gc}");
    assert_eq!(gc["kept_dbs"], 1, "gc={gc}");
    assert!(perm_db.is_file(), "perm_db was wrongly deleted by cache gc");
}
