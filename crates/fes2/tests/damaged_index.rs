//! A damaged index database is moved aside and rebuilt, with a warning.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::TestCache;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct Kb {
    tmp: TempDir,
    cache: TestCache,
    db: PathBuf,
}

impl Kb {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let cache = TestCache::new();
        let mut kb = Self {
            tmp,
            cache,
            db: PathBuf::new(),
        };
        let root = kb.root();
        kb.ok(&["init", root.to_str().unwrap(), "--name", "live"]);
        kb.ok(&[
            "create", "--id", "l-1", "--title", "Live", "--body", "Walrus.",
        ]);
        let health: Value = serde_json::from_str(&kb.ok(&["health"]).0).unwrap();
        kb.db = PathBuf::from(health["cache_db_path"].as_str().unwrap());
        kb
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("live-kb")
    }

    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let root = self.root();
        let cwd = if root.is_dir() {
            root.as_path()
        } else {
            self.tmp.path()
        };
        let out = self
            .cache
            .fes_command(env!("CARGO_BIN_EXE_fes"), cwd)
            .arg("--json")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn ok(&self, args: &[&str]) -> (String, String) {
        let (code, stdout, stderr) = self.run(args);
        assert_eq!(code, 0, "args={args:?} stdout={stdout} stderr={stderr}");
        (stdout, stderr)
    }

    fn moved(&self) -> Vec<PathBuf> {
        let name = self.db.file_name().unwrap().to_str().unwrap();
        let mut found: Vec<PathBuf> = std::fs::read_dir(self.cache.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let f = p.file_name().unwrap().to_str().unwrap();
                f.starts_with(&format!("{name}.damaged-"))
                    && !f.ends_with("-wal")
                    && !f.ends_with("-shm")
            })
            .collect();
        found.sort();
        found
    }
}

fn total(stdout: &str) -> u64 {
    serde_json::from_str::<Value>(stdout).unwrap()["total"]
        .as_u64()
        .unwrap()
}

/// Overwrites every page after the first, so the file still opens as a database.
fn damage_pages(db: &Path) {
    let mut bytes = std::fs::read(db).unwrap();
    assert!(bytes.len() > 8192);
    for b in &mut bytes[4096..] {
        *b = 0xA5;
    }
    std::fs::write(db, bytes).unwrap();
}

#[test]
fn query_moves_a_junk_index_aside_rebuilds_it_and_warns_once() {
    let kb = Kb::new();
    let junk = b"this is not a database, it only sits where one was".repeat(40);
    std::fs::write(&kb.db, &junk).unwrap();

    let (stdout, stderr) = kb.ok(&["query", "Walrus"]);
    assert_eq!(total(&stdout), 1, "{stdout}");
    let moved = kb.moved();
    assert_eq!(moved.len(), 1, "{moved:?}");
    assert_eq!(std::fs::read(&moved[0]).unwrap(), junk, "kept as it was");
    assert!(stderr.contains("warning:"), "{stderr}");
    let moved_name = moved[0].file_name().unwrap().to_str().unwrap();
    assert!(stderr.contains(moved_name), "{stderr}");
    assert!(stderr.contains("change log"), "says what is lost: {stderr}");
    assert!(stderr.contains("fes sync --embed"), "{stderr}");

    let (stdout, stderr) = kb.ok(&["query", "Walrus"]);
    assert_eq!(total(&stdout), 1);
    assert!(!stderr.contains("warning:"), "{stderr}");
    assert_eq!(kb.moved().len(), 1);
}

#[test]
fn sync_and_writes_recover_a_junk_index() {
    let kb = Kb::new();
    std::fs::write(&kb.db, b"junk".repeat(500)).unwrap();
    let (stdout, _) = kb.ok(&["sync"]);
    let synced: Value = serde_json::from_str(&stdout).unwrap();
    assert!(synced["files_indexed"].as_u64().unwrap() >= 1, "{synced}");

    std::fs::write(&kb.db, b"junk".repeat(500)).unwrap();
    kb.ok(&[
        "create", "--id", "l-2", "--title", "Two", "--body", "Walrus.",
    ]);
    assert_eq!(kb.moved().len(), 2);
    assert_eq!(total(&kb.ok(&["query", "Walrus"]).0), 2);
}

#[test]
fn an_index_damaged_past_its_header_is_rebuilt() {
    let kb = Kb::new();
    damage_pages(&kb.db);
    let (stdout, stderr) = kb.ok(&["query", "Walrus"]);
    assert_eq!(total(&stdout), 1);
    assert!(stderr.contains("warning:"), "{stderr}");
    assert_eq!(kb.moved().len(), 1);
}

#[test]
fn a_damaged_lease_database_does_not_move_the_index() {
    let kb = Kb::new();
    let leases = kb.cache.path().join("leases.db");
    let junk = b"junk".repeat(500);
    std::fs::write(&leases, &junk).unwrap();
    let before = std::fs::read(&kb.db).unwrap();
    let (code, _, _) = kb.run(&["queue", "claim", "l-1", "--worker", "w1"]);
    assert_ne!(code, 0);
    assert!(kb.moved().is_empty());
    assert_eq!(std::fs::read(&leases).unwrap(), junk);
    assert_eq!(std::fs::read(&kb.db).unwrap(), before);
}

#[test]
fn sync_help_names_no_rebuild_that_does_not_rebuild() {
    let kb = Kb::new();
    let (help, _) = kb.ok(&["sync", "--help"]);
    assert!(!help.contains("cache gc"), "{help}");
    assert!(help.contains("damaged"), "{help}");
}
