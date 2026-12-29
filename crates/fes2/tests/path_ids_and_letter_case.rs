//! What follows from an id-less file being identified by its path as written: characters a link
//! reads as syntax, records named after an id that differs only in letter case, lookups in the
//! wrong letter case, and a README that looks like an entry.
//!
//! The record tests hold on case-sensitive and case-insensitive file systems. The bugs they pin
//! show only on the second kind: macOS and Windows, or Linux with `TMPDIR` on such a mount.
#![allow(clippy::unwrap_used)]

use crate::common;

use common::run_fes_json;
use serde_json::Value;
use std::path::PathBuf;
use tempfile::TempDir;

struct Fixture {
    _dirs: [TempDir; 2],
    kb: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        // The cache stays off `TMPDIR`: SQLite's WAL does not work on every mount.
        let dirs = [
            TempDir::new().unwrap(),
            TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
        ];
        let (kb, cache) = (dirs[0].path().join("k"), dirs[1].path().to_owned());
        std::fs::create_dir_all(&kb).unwrap();
        std::fs::write(kb.join("kb.yaml"), "name: k\ntypes:\n  note: {}\n").unwrap();
        Self {
            _dirs: dirs,
            kb,
            cache,
        }
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.kb.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        let (code, val, _) = run_fes_json(&self.kb, &self.cache, args);
        (code, val)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, val) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {val}");
        val
    }

    fn findings(&self, rule: &str) -> Vec<Value> {
        let (_, val) = self.run(&["lint"]);
        let all = val["findings"].as_array().unwrap();
        all.iter().filter(|f| f["rule"] == rule).cloned().collect()
    }

    fn verify(&self, id: &str) -> (i32, Value) {
        self.run(&[
            "meta", "verify", id, "--target", "entry", "--source", "src-1", "--note", "checked",
        ])
    }

    fn record_names(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.kb.join(".kb/meta"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.ends_with(".jsonl"))
            .collect();
        names.sort_unstable();
        names
    }

    fn folds_letter_case(&self) -> bool {
        self.kb.join("KB.YAML").exists()
    }

    /// A KB whose record was written for `upper`, and whose file is now `Upper.md`.
    fn renamed_after_verification() -> Self {
        let fx = Self::new();
        fx.write("upper.md", "---\ntitle: U\ntype: note\n---\nText.\n");
        assert_eq!(fx.verify("upper").0, 0);
        assert_eq!(fx.ok(&["get", "upper"])["epistemic"]["state"], "verified");
        std::fs::rename(fx.kb.join("upper.md"), fx.kb.join("t.tmp")).unwrap();
        std::fs::rename(fx.kb.join("t.tmp"), fx.kb.join("Upper.md")).unwrap();
        assert_eq!(fx.record_names(), ["upper.jsonl"]);
        fx
    }
}

#[cfg(unix)]
#[test]
fn a_path_segment_with_link_syntax_is_slugified() {
    let fx = Fixture::new();
    for name in ["Foo:bar", "a#b", "c^d", "e|f", "g[h]", "Kept_Case", "Café"] {
        fx.write(&format!("{name}.md"), "---\ntitle: T\n---\nText.\n");
    }
    fx.write(
        "Sub/x:y.md",
        "---\ntitle: T\n---\n[[foo-bar]] [[a-b]] [[Sub/x-y]] [[Kept_Case]] [[Café]]\n",
    );
    let val = fx.ok(&["query", "--limit", "50"]);
    let mut ids: Vec<&str> = val["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    let want = [
        "Café",
        "Kept_Case",
        "Sub/x-y",
        "a-b",
        "c-d",
        "e-f",
        "foo-bar",
        "g-h",
    ];
    let mut want = want.to_vec();
    want.sort_unstable();
    assert_eq!(ids, want);
    assert_eq!(fx.ok(&["lint"])["error_count"], 0);
}

#[test]
fn a_record_is_read_only_under_the_exact_letter_case_of_its_id() {
    let fx = Fixture::renamed_after_verification();
    for args in [
        &["get", "Upper"][..],
        &["get", "Upper", "--from-index"],
        &["get", "Upper"],
    ] {
        assert_eq!(fx.ok(args)["epistemic"]["state"], "unverified", "{args:?}");
    }
    let listed = fx.ok(&["meta", "list", "Upper"]);
    assert_eq!(listed["records"].as_array().unwrap().len(), 0, "{listed}");
}

#[test]
fn lint_says_which_entry_a_differently_cased_record_belongs_to() {
    let fx = Fixture::renamed_after_verification();
    let found = fx.findings("orphan_meta");
    assert_eq!(found.len(), 1, "{found:?}");
    let msg = found[0]["message"].as_str().unwrap();
    assert!(msg.contains("'upper'") && msg.contains("'Upper'"), "{msg}");
    assert!(!msg.contains("missing entry"), "{msg}");
    let hint = found[0]["hint"].as_str().unwrap();
    assert!(hint.contains("id: upper"), "{hint}");
    assert!(hint.contains("Upper.jsonl"), "{hint}");

    // Both fixes the hint names bring the record back.
    fx.write(
        "Upper.md",
        "---\nid: upper\ntitle: U\ntype: note\n---\nText.\n",
    );
    assert_eq!(fx.findings("orphan_meta").len(), 0);
    assert_eq!(fx.ok(&["get", "upper"])["id"], "upper");
    assert_eq!(fx.record_names(), ["upper.jsonl"]);
}

#[test]
fn renaming_the_record_file_brings_the_record_back() {
    let fx = Fixture::renamed_after_verification();
    let meta = fx.kb.join(".kb/meta");
    std::fs::rename(meta.join("upper.jsonl"), meta.join("t.tmp")).unwrap();
    std::fs::rename(meta.join("t.tmp"), meta.join("Upper.jsonl")).unwrap();
    assert_eq!(fx.findings("orphan_meta").len(), 0);
    assert_eq!(fx.ok(&["get", "Upper"])["epistemic"]["state"], "verified");
}

#[test]
fn a_write_never_reaches_another_ids_record_file() {
    let fx = Fixture::renamed_after_verification();
    let old = fx.kb.join(".kb/meta/upper.jsonl");
    let before = std::fs::read(&old).unwrap();
    let (code, val) = fx.verify("Upper");
    if fx.folds_letter_case() {
        assert_ne!(code, 0, "{val}");
        assert_eq!(val["error"]["code"], "DUPLICATE_ID", "{val}");
        let hint = val["error"]["suggestion"].as_str().unwrap();
        assert!(hint.contains("id: upper"), "{hint}");
    } else {
        assert_eq!(code, 0, "{val}");
        assert_eq!(fx.record_names(), ["Upper.jsonl", "upper.jsonl"]);
    }
    assert_eq!(std::fs::read(&old).unwrap(), before);
}

#[test]
fn deleting_an_entry_leaves_another_ids_record_file_alone() {
    for purge in [false, true] {
        let fx = Fixture::renamed_after_verification();
        let old = fx.kb.join(".kb/meta/upper.jsonl");
        let before = std::fs::read(&old).unwrap();
        let read = fx.ok(&["get", "Upper"]);
        let hash = read["content_hash"].as_str().unwrap();
        let mut args = vec!["delete", "Upper", "--expect-hash", hash];
        if purge {
            args.push("--purge-meta");
        }
        fx.ok(&args);
        assert!(!fx.kb.join("Upper.md").exists());
        assert_eq!(std::fs::read(&old).unwrap(), before, "purge={purge}");
        // The delete is complete: nothing is left to replay on the next command.
        fx.ok(&["lint"]);
    }
}

#[test]
fn a_lookup_in_the_wrong_letter_case_names_the_right_id() {
    let fx = Fixture::new();
    fx.write("Mixed-Case.md", "---\ntitle: M\n---\nText.\n");
    fx.write("other.md", "---\ntitle: O\n---\n[[mixed-case]]\n");
    for args in [
        &["get", "mixed-case"][..],
        &["get", "k:mixed-case"],
        &["get", "mixed-case", "-k", "k"],
        &["get", "mixed-case", "--from-index"],
        &["neighbors", "mixed-case"],
        &["patch", "mixed-case", "--set", "title=X"],
    ] {
        let (code, val) = fx.run(args);
        assert_ne!(code, 0, "{args:?}: {val}");
        assert_eq!(val["error"]["code"], "NOT_FOUND", "{args:?}: {val}");
        let hint = val["error"]["suggestion"].as_str().unwrap_or_default();
        assert!(hint.contains("'Mixed-Case'"), "{args:?}: {val}");
    }
    let (_, val) = fx.run(&["get", "no-such-id"]);
    assert!(val["error"]["suggestion"].is_null(), "{val}");
}

#[test]
fn lint_warns_about_a_readme_written_as_an_entry() {
    let fx = Fixture::new();
    fx.write("README.md", "# Root\n\nNo frontmatter.\n");
    fx.write("docs/README.md", "---\nlicense: mit\n---\n# Docs\n");
    fx.write("a/README.md", "---\nid: a-guide\ntitle: A\n---\nText.\n");
    fx.write("b/ReadMe.md", "---\ntitle: B\ntype: note\n---\nText.\n");
    fx.write("_templates/README.md", "---\ntype: note\n---\nText.\n");
    let found = fx.findings("readme_not_an_entry");
    let mut paths: Vec<&str> = found.iter().map(|f| f["path"].as_str().unwrap()).collect();
    paths.sort_unstable();
    assert_eq!(paths, ["a/README.md", "b/ReadMe.md"], "{found:?}");
    assert!(found.iter().all(|f| f["severity"] == "warning"));
    let val = fx.ok(&["lint"]);
    assert_eq!(val["checked_entries"], 0, "a README is still not an entry");
}

#[test]
fn commit_does_not_stage_another_ids_record_file() {
    let fx = Fixture::renamed_after_verification();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&fx.kb)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.com"]);
    fx.ok(&["commit", "Upper", "-m", "add"]);
    assert_eq!(
        git(&["show", "--name-only", "--format="]).trim(),
        "Upper.md"
    );
}

#[test]
fn migrate_does_not_merge_into_another_ids_record_file() {
    let fx = Fixture::renamed_after_verification();
    fx.write(
        "kb.yaml",
        "version: 2\nname: k\nmeta_format: 1\ntypes:\n  note:\n    fields:\n      work_log: { type: list }\n    meta_fields: [work_log]\n",
    );
    fx.write(
        "Upper.md",
        "---\ntitle: U\ntype: note\nwork_log:\n- date: 2026-01-02\n  note: did it\n  by: me\n---\nText.\n",
    );
    let old = fx.kb.join(".kb/meta/upper.jsonl");
    let before = std::fs::read(&old).unwrap();
    let source = fx.kb.to_str().unwrap();
    let (code, val) = fx.run(&["migrate", source, "--in-place", "--force"]);
    if fx.folds_letter_case() {
        assert_eq!(val["error"]["code"], "DUPLICATE_ID", "{val}");
        let entry = std::fs::read_to_string(fx.kb.join("Upper.md")).unwrap();
        assert!(entry.contains("did it"), "nothing was moved: {entry}");
    } else {
        assert_eq!(code, 0, "{val}");
        assert_eq!(fx.record_names(), ["Upper.jsonl", "upper.jsonl"]);
    }
    assert_eq!(std::fs::read(&old).unwrap(), before);
}
