//! `-C` naming something that is not a directory is refused before any library, cache or daemon is
//! used, and `lint` fails when it could not read any KB in its scope.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::Fes;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A KB to run from (`here`), and a user config whose default library holds another KB (`main`).
/// Either is what a missing `-C` directory used to fall back to.
struct Fixture {
    tmp: TempDir,
    here: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let here = tmp.path().join("here");
        for name in ["here", "main"] {
            let kb = tmp.path().join(name);
            std::fs::create_dir_all(kb.join("notes")).unwrap();
            std::fs::write(
                kb.join("kb.yaml"),
                format!("version: 2\nname: {name}\ntypes:\n  note:\n    fields: {{}}\n"),
            )
            .unwrap();
            std::fs::write(
                kb.join(format!("notes/{name}-1.md")),
                format!("---\nid: {name}-1\ntitle: Secret of {name}\ntype: note\n---\n\nBody.\n"),
            )
            .unwrap();
        }
        let fx = Self { tmp, here };
        fx.write_config(&["main"]);
        fx
    }

    /// Makes the default library hold one KB per folder name.
    fn write_config(&self, folders: &[&str]) {
        let mut text = "default_library = \"lib\"\n[libraries.lib]\n".to_owned();
        for name in folders {
            let dir = self.tmp.path().join(name);
            text.push_str(&format!("{name} = '{}'\n", dir.display()));
        }
        std::fs::write(self.tmp.path().join("config.toml"), text).unwrap();
    }

    fn fes(&self, args: &[&str]) -> Fes {
        Fes::bin(env!("CARGO_BIN_EXE_fes"))
            .cache(self.tmp.path().join("cache"))
            .env("FES2_CONFIG", self.tmp.path().join("config.toml"))
            .env("FES2_NO_DAEMON", "1")
            .env("FES2_FORMAT", "json")
            .current_dir(&self.here)
            .args(args)
    }

    /// Every path under the fixture, cache included.
    fn tree(&self) -> BTreeSet<PathBuf> {
        fn walk(dir: &Path, out: &mut BTreeSet<PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                }
                out.insert(path);
            }
        }
        let mut out = BTreeSet::new();
        walk(self.tmp.path(), &mut out);
        out
    }

    /// Runs `fes -C <dir> <args>` and checks that it refused `dir` and touched nothing.
    fn assert_refused(&self, dir: &str, args: &[&str], problem: &str) {
        let before = self.tree();
        let (code, stdout, stderr) = self.fes(&["-C", dir]).args(args).text();
        let ctx = format!("-C {dir} {args:?}\nstdout: {stdout}\nstderr: {stderr}");
        assert_eq!(code, 2, "{ctx}");
        assert_eq!(stdout, "", "{ctx}");
        let err: Value = serde_json::from_str(&stderr).unwrap();
        assert_eq!(err["error"]["code"], "INVALID_ARGUMENT", "{ctx}");
        let message = err["error"]["message"].as_str().unwrap();
        assert!(message.contains(&format!("'{dir}' {problem}")), "{ctx}");
        assert!(err["error"]["suggestion"].is_string(), "{ctx}");
        assert_eq!(self.tree(), before, "{ctx}");
    }
}

const LINT: &[&str] = &["lint"];
const QUERY: &[&str] = &["query", "Secret"];
const CREATE: &[&str] = &["create", "-t", "note", "--id", "stray", "--title", "Stray"];

#[test]
fn a_bare_missing_name_is_refused() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused("nope", args, "does not exist");
    }
}

#[test]
fn a_missing_relative_path_does_not_fall_back_to_the_kb_around_it() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused("./nope", args, "does not exist");
    }
}

#[test]
fn a_missing_absolute_path_does_not_fall_back_to_the_default_library() {
    let fx = Fixture::new();
    let missing = fx.tmp.path().join("missing").join("path");
    for args in [LINT, QUERY, CREATE] {
        fx.assert_refused(missing.to_str().unwrap(), args, "does not exist");
    }
}

#[test]
fn a_file_is_refused_even_by_commands_that_create_a_directory() {
    let fx = Fixture::new();
    for args in [LINT, QUERY, CREATE, &["init"]] {
        fx.assert_refused("kb.yaml", args, "is not a directory");
    }
}

/// Commands that resolve their directory without the engine, or start a server on it.
#[test]
fn servers_and_setup_commands_refuse_the_same_way() {
    let fx = Fixture::new();
    for args in [
        &["mcp"][..],
        // The bind address is invalid so that a build without the check fails instead of serving.
        &["serve", "--bind", "not-an-address"],
        &["batch"],
        &["status"],
        &["pulse"],
        &["adopt"],
        &["library", "which"],
        &["mcp-setup", "--project"],
        &["feedback", "--slug", "s", "--friction", "f"],
        &["__complete", "ids"],
    ] {
        fx.assert_refused("./nope", args, "does not exist");
    }
}

#[cfg(unix)]
#[test]
fn a_missing_directory_is_refused_before_a_daemon_is_contacted() {
    let fx = Fixture::new();
    let (code, val, _) = fx
        .fes(&["-C", "./nope", "lint"])
        .env_remove("FES2_NO_DAEMON")
        .env("FES2_DAEMON_SOCKET", fx.tmp.path().join("no.sock"))
        .json();
    assert_eq!(code, 2, "{val}");
    assert_eq!(val["error"]["code"], "INVALID_ARGUMENT");
}

#[test]
fn init_and_demo_still_create_their_target_below_a_missing_directory() {
    let fx = Fixture::new();
    for args in [&["init", "sub"][..], &["demo", "--dir", "sub"]] {
        let dir = format!("new-{}", args[0]);
        let (code, _, stderr) = fx.fes(&["-C", &dir]).args(args).text();
        assert_eq!(code, 0, "{args:?}: {stderr}");
        assert!(fx.here.join(dir).join("sub/kb.yaml").is_file(), "{args:?}");
    }
}

#[test]
fn an_existing_directory_without_a_kb_still_uses_the_default_library() {
    let fx = Fixture::new();
    let empty = fx.tmp.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let (code, val, stderr) = fx.fes(&["-C", empty.to_str().unwrap(), "lint"]).json();
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(val["library"], "lib");
    assert_eq!(val["checked_entries"], 1);
}

#[test]
fn lint_fails_when_no_kb_in_scope_could_be_read() {
    let fx = Fixture::new();
    fx.write_config(&["gone", "lost"]);
    let root = fx.tmp.path().to_str().unwrap();

    let (code, stdout, stderr) = fx.fes(&["-C", root, "lint"]).text();
    assert_ne!(code, 0, "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["checked_entries"], 0);
    assert_eq!(report["unreadable_kbs"].as_array().unwrap().len(), 2);
    let err: Value = serde_json::from_str(&stderr).unwrap();
    assert_eq!(
        err["error"]["code"],
        report["unreadable_kbs"][0]["error_code"]
    );
    assert!(err["error"]["message"].as_str().unwrap().contains("'gone'"));

    // Naming one of the KBs fails with the same code.
    let (named_code, named, _) = fx.fes(&["-C", root, "lint", "--kb", "gone"]).json();
    assert_eq!(named_code, code);
    assert_eq!(named["error"]["code"], err["error"]["code"]);

    let (batch_code, line, _) = fx
        .fes(&["-C", root, "batch"])
        .stdin(Some("[\"lint\"]\n"))
        .json();
    assert_eq!(batch_code, code, "{line}");
    assert_eq!(line["result"]["checked_entries"], 0);
}

#[test]
fn lint_with_some_kbs_readable_is_unchanged() {
    let fx = Fixture::new();
    fx.write_config(&["gone", "main"]);
    let (code, stdout, stderr) = fx
        .fes(&["-C", fx.tmp.path().to_str().unwrap(), "lint"])
        .text();
    assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["checked_entries"], 1);
    assert_eq!(report["unreadable_kbs"].as_array().unwrap().len(), 1);
}
