//! Format-contract reads that Pyrite's ADR-0055 L0 suite grades: which files are entries (§2),
//! what an id-less file's id is (§4.4), which fields a read reports, and what
//! `meta_fields: defaults` expands to (§3a.1).
#![allow(clippy::unwrap_used)]

use crate::common;

use common::run_fes_json;
use serde_json::{json, Value};
use std::path::Path;
use tempfile::TempDir;

fn write(kb: &Path, rel: &str, text: &str) {
    let path = kb.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn ok(kb: &Path, cache: &Path, args: &[&str]) -> Value {
    let (code, val, err) = run_fes_json(kb, cache, args);
    assert_eq!(code, 0, "{args:?}: {err} {val}");
    val
}

fn indexed_ids(kb: &Path, cache: &Path) -> Vec<String> {
    let val = ok(kb, cache, &["query", "--limit", "100"]);
    let mut ids: Vec<String> = val["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["id"].as_str().unwrap().to_owned())
        .collect();
    ids.sort_unstable();
    ids
}

#[test]
fn readme_is_not_an_entry_in_any_folder_or_letter_case() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    write(&kb, "README.md", "# Root\n");
    write(
        &kb,
        "sub/README.md",
        "---\nid: sub-readme\ntitle: Sub\n---\nText.\n",
    );
    write(&kb, "sub/deep/ReadMe.md", "# Deep\n");
    write(
        &kb,
        "sub/README-notes.md",
        "---\ntitle: Notes\n---\nAn entry.\n",
    );
    assert_eq!(indexed_ids(&kb, &cache), ["sub/README-notes"]);
    assert_eq!(ok(&kb, &cache, &["lint"])["checked_entries"], 1);
}

#[test]
fn create_and_move_refuse_a_path_that_would_not_be_an_entry() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    write(
        &kb,
        "kb.yaml",
        "version: 2\nname: k\ntypes:\n  note:\n    fields: {}\n",
    );
    write(
        &kb,
        "a.md",
        "---\nid: a\ntitle: A\ntype: note\n---\nBody.\n",
    );
    for id in ["readme", "sub/readme"] {
        let args = [
            "create", "-t", "note", "--id", id, "--title", "R", "--body", "x",
        ];
        let (code, val, _) = run_fes_json(&kb, &cache, &args);
        assert_eq!(code, 2, "{id}: {val}");
        assert_eq!(val["error"]["code"], "INVALID_ARGUMENT", "{id}: {val}");
        assert!(!kb.join(format!("{id}.md")).exists());
    }
    let (code, val, _) = run_fes_json(&kb, &cache, &["move", "a", "sub/README.md"]);
    assert_eq!(code, 2, "{val}");
    assert!(kb.join("a.md").exists());
}

#[test]
fn an_id_less_file_is_identified_by_its_path_as_written() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    write(
        &kb,
        "Mixed-Case.md",
        "---\ntitle: Mixed\n---\nSee [[linker]].\n",
    );
    write(&kb, "Notes/My_Note.md", "---\ntitle: My note\n---\nBody.\n");
    write(
        &kb,
        "linker.md",
        "---\nid: linker\ntitle: L\n---\n[[Mixed-Case]] and [[mixed-case]].\n",
    );
    assert_eq!(
        indexed_ids(&kb, &cache),
        ["Mixed-Case", "Notes/My_Note", "linker"]
    );
    assert_eq!(ok(&kb, &cache, &["get", "Mixed-Case"])["id"], "Mixed-Case");
    assert_eq!(ok(&kb, &cache, &["lint"])["error_count"], 0);
}

#[test]
fn a_title_the_file_does_not_hold_is_not_reported_as_a_field() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    write(
        &kb,
        "untitled.md",
        "---\ntype: note\nmood: calm\n---\n# From heading\n",
    );
    write(&kb, "titled.md", "---\ntitle: Written\n---\nBody.\n");
    write(&kb, "plain.md", "# Plain heading\n\nNo frontmatter.\n");
    for from_index in [&[][..], &["--from-index"][..]] {
        for (id, title, written) in [
            ("untitled", "From heading", false),
            ("plain", "Plain heading", false),
            ("titled", "Written", true),
        ] {
            let val = ok(&kb, &cache, &[&["get", id], from_index].concat());
            assert_eq!(val["title"], title, "{val}");
            assert_eq!(val["fields"].get("title").is_some(), written, "{val}");
        }
    }
    let hits = ok(&kb, &cache, &["query", "--include-fields"]);
    for hit in hits["hits"].as_array().unwrap() {
        let written = hit["id"] == "titled";
        assert!(hit["title"].is_string(), "{hit}");
        assert_eq!(hit["fields"].get("title").is_some(), written, "{hit}");
    }
    assert_eq!(
        ok(&kb, &cache, &["query", "--where", "title=From heading"])["total"],
        1
    );
}

#[test]
fn schema_reports_what_meta_fields_expands_to() {
    let tmp = TempDir::new().unwrap();
    let (kb, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
    write(
        &kb,
        "kb.yaml",
        "version: 2\nname: k\ntypes:\n  person:\n    meta_fields: defaults\n  task:\n    meta_fields: defaults\n  report:\n    meta_fields: [\"sources[].verified\", status]\n  note:\n    fields: {}\n",
    );
    let val = ok(&kb, &cache, &["schema"]);
    let types = &val["kbs"][0]["types"];
    let every = ["created_at", "updated_at", "reviews", "qa_assessments"];
    assert_eq!(types["person"]["meta_fields"], json!(every));
    let mut task = every.to_vec();
    task.extend([
        "status_change_log",
        "agent_context",
        "evidence",
        "checkpoints",
    ]);
    assert_eq!(types["task"]["meta_fields"], json!(task));
    // A refused declaration (`status` is never meta) is not in effect.
    assert_eq!(
        types["report"]["meta_fields"],
        json!(["sources[].verified"])
    );
    assert!(types["note"].get("meta_fields").is_none());
}
