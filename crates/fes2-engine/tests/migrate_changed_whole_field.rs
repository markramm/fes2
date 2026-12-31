#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes migrate` leaves a whole field in the file when the records already in the ledger would make
//! it read as another value (ADR-0055 3.2).

use crate::meta_inline_markers::{frontmatter, Kb};
use fes2_model::{ErrorCode, MigrateRequest, Request};
use serde_json::{json, Value};

/// The value of `field` for a reader: the file's, or else the one both ledger views give.
fn read(kb: &Kb, field: &str) -> Value {
    if let Some(value) = frontmatter(&kb.file()).get(field) {
        return value.clone();
    }
    let got = kb.get();
    let value = got.meta_fields.unwrap()[field].clone();
    assert_eq!(got.kb_meta.unwrap().fields[field], value);
    value
}

/// Migrates `first`, then `second`, and checks that the second one stays in the file.
fn assert_second_stays(first: &str, second: &str) {
    let kb = Kb::new(&["log"], first);
    kb.migrate();
    assert!(!kb.file().contains("log"), "{}", kb.file());
    let ledger = kb.ledger();
    kb.write(second);
    let file = kb.file();
    let out = kb.migrate();
    assert_eq!((kb.file(), kb.ledger()), (file.clone(), ledger.clone()));
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("'n1'") && w.contains("'log'")),
        "{:?}",
        out.warnings
    );
    assert!(out.moved_fields.is_empty(), "{:?}", out.moved_fields);
    assert_eq!(kb.get().kb_meta.unwrap().both, ["log"]);

    kb.inline();
    assert_eq!((kb.file(), kb.ledger()), (file, ledger));
}

#[test]
fn a_changed_list_is_not_merged_with_its_older_items() {
    assert_second_stays("log: [x, y]\n", "log: [y]\n");
    assert_second_stays("log: [x, y]\n", "log: [z]\n");
    assert_second_stays("log: [x, y]\n", "log: [y, x]\n");
    assert_second_stays("log: [x, y]\n", "log: [x, new, y]\n");
}

#[test]
fn a_list_that_replaces_a_text_value_is_not_hidden_behind_it() {
    assert_second_stays("log: checked\n", "log: [x, y]\n");
}

#[test]
fn a_changed_whole_field_still_moves_when_the_ledger_then_gives_its_value() {
    for (first, second) in [
        ("log: [x, y]\n", "log: [x, y]\n"),
        ("log: [x, y]\n", "log: [x, y, z]\n"),
        ("log: [x, y]\n", "log: checked\n"),
        ("log: checked\n", "log: again\n"),
        ("log: checked\n", "log: {by: lead}\n"),
    ] {
        let kb = Kb::new(&["log"], first);
        kb.migrate();
        kb.write(second);
        let before = frontmatter(&kb.file());
        let out = kb.migrate();
        assert!(!kb.file().contains("log"), "{second}: {:?}", out.warnings);
        assert_eq!(read(&kb, "log"), before["log"], "{second}");
        kb.inline();
        assert_eq!(frontmatter(&kb.file()), before, "{second}");
    }
}

/// A list after a text value after the same list: the old item records are still in force.
#[test]
fn a_list_that_returns_after_a_text_value_is_not_lost() {
    let kb = Kb::new(&["log"], "log: [x]\n");
    kb.migrate();
    for (fields, value) in [("log: text\n", json!("text")), ("log: [x]\n", json!(["x"]))] {
        kb.write(fields);
        kb.migrate();
        assert_eq!(read(&kb, "log"), value);
    }
}

/// A release before the `inlined` marker left the records in force after it wrote them back.
#[test]
fn a_list_edited_after_an_unmarked_inline_keeps_only_its_own_items() {
    let kb = Kb::new(&["log"], "log: [one, z]\n");
    kb.migrate();
    kb.write("log: [two, z]\n");
    kb.inline();
    kb.migrate();
    kb.inline();
    assert_eq!(frontmatter(&kb.file())["log"], json!(["two", "z"]));
}

#[test]
fn the_other_declared_fields_of_the_entry_still_move() {
    let kb = Kb::new(&["log", "note", "prov.a"], "log: [x, y]\n");
    kb.migrate();
    kb.write("log: [y]\nnote: checked\nprov:\n  model: m\n  a: 1\n");
    let before = frontmatter(&kb.file());
    let dry = kb.migrate_with(MigrateRequest {
        dry_run: true,
        ..Default::default()
    });
    let out = kb.migrate();
    assert_eq!(dry.moved_fields, out.moved_fields);
    assert_eq!(dry.warnings, out.warnings);
    assert_eq!(dry.meta_records_written, 2);
    assert_eq!(
        out.moved_fields.keys().collect::<Vec<_>>(),
        ["note", "prov.a"]
    );
    assert_eq!(read(&kb, "log"), json!(["y"]));
    assert_eq!(read(&kb, "note"), "checked");
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

/// With `--out`, the records of the output copy count too, because the ledgers are merged.
#[test]
fn an_output_directory_used_before_does_not_change_the_value() {
    let kb = Kb::new(&["log"], "log: [x, y]\n");
    let dest = kb.root.with_file_name("dest");
    let to_dest = |dry_run| MigrateRequest {
        out: Some(dest.clone()),
        dry_run,
        ..Default::default()
    };
    kb.migrate_with(to_dest(false));
    kb.write("log: [y]\n");
    let dry = kb.migrate_with(to_dest(true));
    let out = kb.migrate_with(to_dest(false));
    assert_eq!(dry.warnings, out.warnings);
    let copy = std::fs::read_to_string(dest.join("n1.md")).unwrap();
    assert_eq!(frontmatter(&copy)["log"], json!(["y"]));
}

/// Without the ledger, nothing says whether the field may move, so the run stops.
#[test]
fn a_ledger_that_cannot_be_read_stops_the_migration() {
    let kb = Kb::new(&["log"], "log: [x]\n");
    std::fs::create_dir_all(kb.root.join(".kb/meta/n1.jsonl")).unwrap();
    let file = kb.file();
    for dry_run in [true, false] {
        let err = kb
            .engine()
            .execute(Request::Migrate(MigrateRequest {
                source: kb.root.clone(),
                in_place: true,
                force: true,
                dry_run,
                ..Default::default()
            }))
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::IoError, "{err:?}");
        assert_eq!(kb.file(), file);
    }
}

/// An unreadable ledger matters only to an entry that would move something into it.
#[test]
fn a_ledger_nothing_moves_into_is_not_read() {
    for fields in ["log: ~\n", "log: []\n", "log: [x]\nmetadata:\n  log: [x]\n"] {
        let kb = Kb::new(&["log"], fields);
        std::fs::create_dir_all(kb.root.join(".kb/meta/n1.jsonl")).unwrap();
        let other = "---\nid: n2\ntype: note\ntitle: Other\nlog: [x]\n---\nBody.\n";
        std::fs::write(kb.root.join("n2.md"), other).unwrap();
        let file = kb.file();
        let out = kb.migrate();
        assert_eq!(out.moved_fields["log"], 1, "{fields}");
        assert_eq!(kb.file(), file);
    }
}

#[test]
fn a_ledger_that_two_files_share_is_not_read() {
    let kb = Kb::new(&["log"], "log: [x]\n");
    std::fs::create_dir_all(kb.root.join(".kb/meta/n1.jsonl")).unwrap();
    std::fs::copy(kb.root.join("n1.md"), kb.root.join("copy.md")).unwrap();
    let file = kb.file();
    let out = kb.migrate();
    assert_eq!(out.skipped.len(), 2, "{:?}", out.warnings);
    assert_eq!(kb.file(), file);
}
