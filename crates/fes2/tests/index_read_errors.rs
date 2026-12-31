//! An index whose pages cannot be read for a while is not damaged: it stays where it is.
//!
//! The read errors are real ones: a small C library, preloaded into `fes`, makes `pread` fail.
#![cfg(unix)]
#![allow(clippy::unwrap_used)]

use crate::common;

use common::TestCache;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;

const PRELOAD: &str = if cfg!(target_os = "macos") {
    "DYLD_INSERT_LIBRARIES"
} else {
    "LD_PRELOAD"
};
/// Page 100: the schema and the first pages of each table can still be read.
const FAIL_FROM: &str = "405504";
const EIO: &str = "5";

fn etimedout() -> &'static str {
    if cfg!(target_os = "macos") {
        "60"
    } else {
        "110"
    }
}

struct Kb {
    tmp: TempDir,
    cache: TestCache,
    db: PathBuf,
}

impl Kb {
    /// 400 notes, so that the index has a few hundred pages.
    fn new() -> Self {
        let mut kb = Self {
            tmp: TempDir::new().unwrap(),
            cache: TestCache::new(),
            db: PathBuf::new(),
        };
        let root = kb.root();
        kb.ok(&["init", root.to_str().unwrap(), "--name", "live"]);
        kb.ok(&["create", "--id", "n-0", "--title", "N", "--body", "Walrus."]);
        let note = kb.files_named("n-0.md").remove(0);
        let text = std::fs::read_to_string(&note).unwrap();
        for i in 1..400 {
            let copy = text.replace("n-0", &format!("n-{i}"));
            std::fs::write(note.with_file_name(format!("n-{i}.md")), copy).unwrap();
        }
        kb.ok(&["sync"]);
        let health: Value = serde_json::from_str(&kb.ok(&["health"])).unwrap();
        kb.db = PathBuf::from(health["cache_db_path"].as_str().unwrap());
        kb
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("live-kb")
    }

    fn files_named(&self, name: &str) -> Vec<PathBuf> {
        let mut dirs = vec![self.root()];
        let mut found = Vec::new();
        while let Some(dir) = dirs.pop() {
            for path in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if path.is_dir() {
                    dirs.push(path);
                } else if path.ends_with(name) {
                    found.push(path);
                }
            }
        }
        found
    }

    fn command(&self, args: &[&str]) -> Command {
        let root = self.root();
        let cwd = if root.is_dir() {
            root.as_path()
        } else {
            self.tmp.path()
        };
        let mut cmd = self.cache.fes_command(env!("CARGO_BIN_EXE_fes"), cwd);
        cmd.arg("--json").args(args);
        cmd
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.command(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn query_with_failing_reads(&self, errno: &str) -> Output {
        let lib = build_failing_reads(self.tmp.path());
        self.command(&["query", "Walrus", "--limit", "500"])
            .env(PRELOAD, lib)
            .env("FAIL_FILE", self.db.file_name().unwrap())
            .env("FAIL_FROM", FAIL_FROM)
            .env("FAIL_ERRNO", errno)
            .output()
            .unwrap()
    }

    fn moved(&self) -> usize {
        std::fs::read_dir(self.cache.path())
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                let name = name.to_string_lossy();
                name.contains(".damaged-") && !name.ends_with("-wal") && !name.ends_with("-shm")
            })
            .count()
    }

    /// Leaves pages behind that no table uses, the first of them past `FAIL_FROM`.
    fn free_pages(&self) {
        let big = self.root().join("big.md");
        let note = std::fs::read_to_string(self.files_named("n-0.md").remove(0)).unwrap();
        let body = "Walrus and carpenter. ".repeat(100_000);
        std::fs::write(&big, note.replace("n-0", "big") + &body).unwrap();
        self.ok(&["sync"]);
        std::fs::remove_file(&big).unwrap();
        self.ok(&["sync"]);
        let header = std::fs::read(&self.db).unwrap();
        let first_free_page = u32::from_be_bytes(header[32..36].try_into().unwrap());
        assert!(first_free_page >= 101, "{first_free_page}");
    }

    fn assert_moves_when_the_disk_fails(&self) {
        let out = self.query_with_failing_reads(EIO);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("was damaged"), "{stderr}");
        assert_eq!(self.moved(), 1);
    }

    fn assert_stays_when_reads_time_out(&self) {
        let changes = self.ok(&["changes"]);
        assert!(changes.contains("n-399"), "{changes}");
        let out = self.query_with_failing_reads(etimedout());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "the reads did not fail: {stderr}");
        assert!(!stderr.contains("was damaged"), "{stderr}");
        assert_eq!(self.moved(), 0, "{stderr}");
        assert_eq!(self.ok(&["changes"]), changes);
    }
}

fn build_failing_reads(dir: &Path) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/failing_reads.c");
    let lib = dir.join("failing_reads.so");
    let built = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&lib)
        .arg(source)
        .output()
        .unwrap();
    assert!(built.status.success(), "{built:?}");
    lib
}

#[test]
fn an_index_with_table_pages_that_cannot_be_read_stays() {
    Kb::new().assert_stays_when_reads_time_out();
}

/// SQLite reports an unreadable page of its free list in other words, and without the error code.
#[test]
fn an_index_with_free_pages_that_cannot_be_read_stays() {
    let kb = Kb::new();
    kb.free_pages();
    kb.assert_stays_when_reads_time_out();
}

/// SQLite counts `EIO`, which a failing disk gives, as damage, and so does FeS2.
#[test]
fn an_index_on_a_failing_disk_is_moved() {
    let kb = Kb::new();
    kb.assert_moves_when_the_disk_fails();
    let kb = Kb::new();
    kb.free_pages();
    kb.assert_moves_when_the_disk_fails();
}
