//! A write without `--kb` picks its KB from every KB the library lists, so one that cannot be read
//! right now makes the choice ambiguous instead of sending the write to another KB. The same holds
//! for a write by bare id: the KB that cannot be read may have an entry with that id too.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::Fes;
use serde_json::Value;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A folder with a KB per name, and a `.fes2-library.toml` that the test writes.
struct Fixture {
    tmp: TempDir,
}

impl Fixture {
    fn new(kbs: &[&str], library: &str) -> Self {
        let fx = Self {
            tmp: TempDir::new().unwrap(),
        };
        for name in kbs {
            std::fs::create_dir_all(fx.kb(name).join("notes")).unwrap();
            std::fs::write(
                fx.kb(name).join("kb.yaml"),
                format!("version: 2\nname: {name}\ntypes:\n  note:\n    default_path: \"notes/{{id}}.md\"\n    fields: {{}}\n{TASK}"),
            )
            .unwrap();
        }
        std::fs::write(
            fx.root().join(".fes2-library.toml"),
            format!("library = \"lib\"\n[kbs]\n{library}"),
        )
        .unwrap();
        fx
    }

    fn root(&self) -> PathBuf {
        self.tmp.path().join("ws")
    }

    fn kb(&self, name: &str) -> PathBuf {
        self.root().join(name)
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> (i32, Value, String) {
        Fes::bin(env!("CARGO_BIN_EXE_fes"))
            .cache(self.tmp.path().join("cache"))
            .env("FES2_CONFIG", self.tmp.path().join("config.toml"))
            .env("FES2_NO_DAEMON", "1")
            .env("FES2_FORMAT", "json")
            .env("EDITOR", "true")
            .current_dir(cwd)
            .args(args)
            .json()
    }

    fn notes(&self, kb: &str) -> usize {
        std::fs::read_dir(self.kb(kb).join("notes"))
            .unwrap()
            .count()
    }

    /// `args` must be refused with `beta` named as the unreadable KB, and leave `alpha` empty.
    fn assert_ambiguous(&self, args: &[&str]) {
        let (code, val, stderr) = self.run(&self.root(), args);
        let ctx = format!("{args:?}: {val} {stderr}");
        assert_eq!(code, 2, "{ctx}");
        assert_eq!(val["error"]["code"], "INVALID_ARGUMENT", "{ctx}");
        assert_eq!(
            val["error"]["candidate_kbs"],
            serde_json::json!(["alpha", "beta"]),
            "{ctx}"
        );
        let message = val["error"]["message"].as_str().unwrap();
        assert!(message.contains("'beta' cannot be read"), "{ctx}");
        let suggestion = val["error"]["suggestion"].as_str().unwrap();
        assert!(suggestion.contains("--kb"), "{ctx}");
        assert_eq!(self.notes("alpha"), 0, "{ctx}");
        assert!(!self.kb("alpha").join(".kb/artifacts").exists(), "{ctx}");
    }
}

const TASK: &str = "  task:
    default_path: \"notes/{id}.md\"
    fields:
      status: { type: select, options: [open, done] }
    protocols:
      claimable: { state: status, dispatchable_states: [open], approved_state: done }
";
const TWO: &str = "alpha = \"alpha\"\nbeta = \"beta\"\n";
const CREATE: &[&str] = &["create", "-t", "note", "--id", "stray", "--title", "Stray"];

/// `beta` is listed but its folder is gone, which counts as unreadable on every platform.
#[test]
fn a_write_without_a_kb_is_refused_while_another_kb_cannot_be_read() {
    let fx = Fixture::new(&["alpha"], TWO);
    std::fs::write(fx.root().join("report.txt"), "evidence").unwrap();

    fx.assert_ambiguous(CREATE);
    fx.assert_ambiguous(&[CREATE, &["--dry-run"]].concat());
    fx.assert_ambiguous(&["artifact", "attach", "report.txt"]);

    let (code, val, stderr) = fx.run(&fx.root(), &[CREATE, &["--kb", "alpha"]].concat());
    assert_eq!(code, 0, "{val} {stderr}");
    assert_eq!(val["entry_ref"], "alpha:stray");
    assert_eq!(fx.notes("alpha"), 1);
}

#[test]
fn reads_without_a_kb_still_answer_from_the_readable_kb() {
    let fx = Fixture::new(&["alpha"], TWO);
    let (code, val, stderr) = fx.run(&fx.root(), &[CREATE, &["--kb", "alpha"]].concat());
    assert_eq!(code, 0, "{val} {stderr}");

    let (code, val, stderr) = fx.run(&fx.root(), &["query", "Stray"]);
    assert_eq!(code, 0, "{val} {stderr}");
    assert_eq!(val["unreadable_kbs"][0]["kb"], "beta", "{val}");
    let (code, val, stderr) = fx.run(&fx.root(), &["get", "stray"]);
    assert_eq!(code, 0, "{val} {stderr}");
}

/// A read-only KB is never a write target, so whether it can be read does not matter.
#[test]
fn an_unreadable_kb_mounted_read_only_does_not_make_a_write_ambiguous() {
    let fx = Fixture::new(
        &["alpha"],
        "alpha = \"alpha\"\nbeta = { path = \"beta\", read_only = true }\n",
    );
    let (code, val, stderr) = fx.run(&fx.root(), CREATE);
    assert_eq!(code, 0, "{val} {stderr}");
    assert_eq!(val["entry_ref"], "alpha:stray");

    // The same through a library in the user config.
    let fx = Fixture::new(&["alpha"], "");
    std::fs::remove_file(fx.root().join(".fes2-library.toml")).unwrap();
    std::fs::write(
        fx.tmp.path().join("config.toml"),
        format!(
            "default_library = \"lib\"\n[libraries.lib]\nalpha = '{}'\nbeta = {{ path = '{}', read_only = true }}\n",
            fx.kb("alpha").display(),
            fx.kb("beta").display()
        ),
    )
    .unwrap();
    let (code, val, stderr) = fx.run(&fx.root(), CREATE);
    assert_eq!(code, 0, "{val} {stderr}");
    assert_eq!(val["entry_ref"], "alpha:stray");
}

#[test]
fn a_library_with_one_kb_needs_no_kb_name() {
    let fx = Fixture::new(&["alpha"], "alpha = \"alpha\"\n");
    let (code, val, stderr) = fx.run(&fx.root(), CREATE);
    assert_eq!(code, 0, "{val} {stderr}");
    assert_eq!(val["entry_ref"], "alpha:stray");
}

const SAME: &str = "---\nid: same\ntype: task\ntitle: Same\nstatus: open\n---\n\nBody.\n";

/// Every write that finds its entry by id, with the id as `{id}`.
const WRITES_BY_ID: &[&str] = &[
    "patch {id} --set title=Changed",
    "patch {id} --set title=Changed --dry-run",
    "move {id} notes/moved.md --force",
    "delete {id} --force",
    "edit {id}",
    "commit {id} -m x",
    "meta log {id} --note x",
    "meta inline --id {id}",
    "queue claim {id} --worker w",
    "queue heartbeat {id} --worker w",
    "queue release {id} --worker w",
    "queue transition {id} done --worker w",
    "queue absorb {id} --note x",
    "orient {id} --claim w",
];

impl Fixture {
    /// `alpha` and `beta` both hold `same`, and both are indexed.
    fn with_same_in_both() -> Self {
        let fx = Self::new(&["alpha", "beta"], TWO);
        for kb in ["alpha", "beta"] {
            std::fs::write(fx.kb(kb).join("notes/same.md"), SAME).unwrap();
        }
        let (code, val, stderr) = fx.run(&fx.root(), &["sync"]);
        assert_eq!(code, 0, "{val} {stderr}");
        fx
    }

    fn git(&self, args: &[&str]) {
        let out = std::process::Command::new("git")
            .current_dir(self.kb("alpha"))
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    /// `command` must be refused with both KBs named, and leave the copy in `alpha` as it was.
    fn assert_id_refused(&self, cwd: &Path, command: &str) {
        let args: Vec<&str> = command.split(' ').collect();
        let (code, val, stderr) = self.run(cwd, &args);
        let ctx = format!("{command}: {val} {stderr}");
        assert_eq!(code, 2, "{ctx}");
        assert_eq!(val["error"]["code"], "INVALID_ARGUMENT", "{ctx}");
        assert_eq!(
            val["error"]["candidate_kbs"],
            serde_json::json!(["alpha", "beta"]),
            "{ctx}"
        );
        let message = val["error"]["message"].as_str().unwrap();
        assert!(message.contains("'beta' cannot be read"), "{ctx}");
        let suggestion = val["error"]["suggestion"].as_str().unwrap();
        assert!(suggestion.contains("--kb alpha"), "{ctx}");
        assert_eq!(self.notes("alpha"), 1, "{ctx}");
        let text = std::fs::read_to_string(self.kb("alpha").join("notes/same.md")).unwrap();
        assert_eq!(text, SAME, "{ctx}");
        assert!(!self.kb("alpha").join(".kb/meta").exists(), "{ctx}");
    }
}

#[test]
fn a_write_by_bare_id_is_refused_while_another_kb_cannot_be_read() {
    let fx = Fixture::with_same_in_both();
    std::fs::remove_dir_all(fx.kb("beta")).unwrap();

    for command in WRITES_BY_ID {
        fx.assert_id_refused(&fx.root(), &command.replace("{id}", "same"));
        fx.assert_id_refused(&fx.root(), &command.replace("{id}", "notes/same.md"));
    }
    let (_, val, stderr) = fx.run(&fx.root(), &["queue", "check-ready", "same"]);
    assert_eq!(val["ready"], true, "nobody holds a lease: {val} {stderr}");
}

/// The index cannot tell that `beta` has the id, because `beta` was never indexed.
#[test]
fn a_claim_from_the_index_is_refused_while_another_kb_cannot_be_read() {
    let fx = Fixture::new(&["alpha"], TWO);
    std::fs::write(fx.kb("alpha").join("notes/same.md"), SAME).unwrap();
    fx.assert_id_refused(&fx.root(), "orient same --claim w --from-index");
}

#[test]
fn a_write_that_names_its_kb_works_while_another_kb_cannot_be_read() {
    for (id, kb) in [("same", &["--kb", "alpha"][..]), ("alpha:same", &[])] {
        for command in [
            "patch {id} --set title=Changed",
            "move {id} notes/moved.md --force",
            "delete {id} --force",
            "queue claim {id} --worker w",
            "orient {id} --claim w",
            "meta log {id} --note x",
        ] {
            let fx = Fixture::with_same_in_both();
            std::fs::remove_dir_all(fx.kb("beta")).unwrap();
            let command = command.replace("{id}", id);
            let args: Vec<&str> = command.split(' ').chain(kb.iter().copied()).collect();
            let (code, val, stderr) = fx.run(&fx.root(), &args);
            assert_eq!(code, 0, "{args:?}: {val} {stderr}");
        }
    }
}

#[test]
fn reads_by_bare_id_still_answer_from_the_readable_kb() {
    let fx = Fixture::with_same_in_both();
    std::fs::remove_dir_all(fx.kb("beta")).unwrap();
    for command in ["get same", "orient same", "meta list same", "claims same"] {
        let args: Vec<&str> = command.split(' ').collect();
        let (code, val, stderr) = fx.run(&fx.root(), &args);
        assert_eq!(code, 0, "{command}: {val} {stderr}");
    }
}

/// `commit` finds a deleted entry in git, not in the index.
#[test]
fn a_commit_of_a_deleted_entry_by_bare_id_is_refused_too() {
    let fx = Fixture::with_same_in_both();
    fx.git(&["init", "-q"]);
    fx.git(&["add", "kb.yaml", "notes/same.md"]);
    fx.git(&["commit", "-q", "-m", "start"]);
    std::fs::remove_file(fx.kb("alpha").join("notes/same.md")).unwrap();
    std::fs::remove_dir_all(fx.kb("beta")).unwrap();

    let commit = ["commit", "same", "-m", "x", "--dry-run"];
    let (code, val, stderr) = fx.run(&fx.root(), &commit);
    assert_eq!(code, 2, "{val} {stderr}");
    let message = val["error"]["message"].as_str().unwrap();
    assert!(message.contains("'beta' cannot be read"), "{val}");

    let (code, val, stderr) = fx.run(&fx.root(), &[&commit[..], &["--kb", "alpha"]].concat());
    assert_eq!(code, 0, "{val} {stderr}");
}

#[test]
fn an_unreadable_kb_mounted_read_only_does_not_stop_a_write_by_bare_id() {
    let fx = Fixture::new(
        &["alpha"],
        "alpha = \"alpha\"\nbeta = { path = \"beta\", read_only = true }\n",
    );
    std::fs::write(fx.kb("alpha").join("notes/same.md"), SAME).unwrap();
    let (code, val, stderr) = fx.run(&fx.root(), &["patch", "same", "--set", "title=Changed"]);
    assert_eq!(code, 0, "{val} {stderr}");
}

#[cfg(unix)]
mod locked {
    use super::{Fixture, CREATE, TWO};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// Locks a directory until dropped, so that the fixture can be removed.
    struct Locked(PathBuf);

    impl Locked {
        /// `None` as root, who may read it anyway.
        fn new(dir: PathBuf) -> Option<Self> {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o000)).unwrap();
            let locked = Self(dir);
            std::fs::read_dir(&locked.0).is_err().then_some(locked)
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
        }
    }

    /// The whole KB is locked, or only a folder in it, which is found later, while indexing.
    #[test]
    fn a_locked_kb_does_not_send_its_writes_to_the_other_one() {
        for locked in ["beta", "beta/notes"] {
            let fx = Fixture::new(&["alpha", "beta"], TWO);
            let Some(_guard) = Locked::new(fx.root().join(locked)) else {
                return;
            };
            fx.assert_ambiguous(CREATE);
            fx.assert_ambiguous(&[&["-C", "beta"], CREATE].concat());

            let (code, val, _) = fx.run(&fx.root(), &[CREATE, &["--kb", "beta"]].concat());
            assert_eq!(code, 1, "{locked}: {val}");
            assert_eq!(val["error"]["code"], "PERMISSION_DENIED", "{locked}");
            assert_eq!(fx.notes("alpha"), 0, "{locked}");
        }
    }

    #[test]
    fn a_locked_kb_does_not_send_a_write_by_bare_id_to_the_other_one() {
        for locked in ["beta", "beta/notes"] {
            let fx = Fixture::with_same_in_both();
            let Some(_guard) = Locked::new(fx.root().join(locked)) else {
                return;
            };
            fx.assert_id_refused(&fx.root(), "patch same --set title=Changed");
            fx.assert_id_refused(&fx.root(), "-C beta patch same --set title=Changed");
        }
    }

    /// `read_only` in `kb.yaml` counts too when the file could still be read.
    #[test]
    fn a_read_only_kb_with_a_locked_folder_does_not_make_a_write_ambiguous() {
        let fx = Fixture::new(&["alpha", "beta"], TWO);
        std::fs::write(
            fx.kb("beta").join("kb.yaml"),
            "version: 2\nname: beta\nread_only: true\ntypes:\n  note:\n    fields: {}\n",
        )
        .unwrap();
        let Some(_guard) = Locked::new(fx.kb("beta").join("notes")) else {
            return;
        };
        let (code, val, stderr) = fx.run(&fx.root(), CREATE);
        assert_eq!(code, 0, "{val} {stderr}");
        assert_eq!(val["entry_ref"], "alpha:stray");
    }
}
