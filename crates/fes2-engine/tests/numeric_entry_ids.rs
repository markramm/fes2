#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! An `id:` that YAML reads as a number or a boolean is still the entry's id, as text, for every
//! command: `migrate`, `meta inline`, reads, `move` and `commit` (ADR-0055 4.1).

use super::meta_inline_markers::Kb;
use fes2_model::{
    CommitRequest, EntryProjection, GetRequest, LintRequest, MetaInlineRequest, MigrateRequest,
    MoveRequest, Outcome, Request,
};
use serde_json::json;

/// How the file spells the id, and the id it gives.
const IDS: [(&str, &str); 6] = [
    ("2024", "2024"),
    ("-3", "-3"),
    ("0x10", "16"),
    ("1.50", "1.5"),
    ("1.0", "1.0"),
    ("true", "true"),
];

fn kb_with_id(spelled: &str) -> Kb {
    let kb = Kb::new(&["note"], "note: v\n");
    kb.edit("id: n1", &format!("id: {spelled}"));
    kb
}

fn get(kb: &Kb, id: &str) -> EntryProjection {
    let Outcome::Entry(got) = kb
        .engine()
        .execute(Request::Get(GetRequest {
            id: id.into(),
            with_meta_fields: true,
            ..Default::default()
        }))
        .unwrap_or_else(|e| panic!("get {id}: {}", e.message))
    else {
        panic!("expected Outcome::Entry");
    };
    *got
}

#[test]
fn a_value_moved_out_of_an_entry_with_a_numeric_id_is_read_and_restored() {
    for (spelled, id) in IDS {
        let kb = kb_with_id(spelled);
        let before = kb.file();
        kb.migrate();
        assert!(!kb.file().contains("note: v"), "{}", kb.file());
        assert!(kb.root.join(format!(".kb/meta/{id}.jsonl")).is_file());

        for handle in [id, "n1.md"] {
            let got = get(&kb, handle);
            assert_eq!(got.id, id);
            assert_eq!(
                got.meta_fields.unwrap().get("note"),
                Some(&json!("v")),
                "{handle}"
            );
        }

        let out = kb.inline();
        assert_eq!(out.entries_updated, 1, "id: {spelled}: {:?}", out.warnings);
        assert_eq!(kb.file(), before);
    }
}

#[test]
fn inline_of_one_entry_and_migrate_inline_find_a_numeric_id() {
    let kb = kb_with_id("2024");
    let before = kb.file();
    kb.migrate();
    kb.inline_with(MetaInlineRequest {
        id: Some("2024".into()),
        ..Default::default()
    });
    assert_eq!(kb.file(), before);

    let kb = kb_with_id("2024");
    kb.migrate();
    kb.migrate_with(MigrateRequest {
        in_place: true,
        inline: true,
        ..Default::default()
    });
    assert_eq!(kb.file(), before);
}

#[test]
fn a_moved_entry_keeps_its_numeric_id_and_its_ledger() {
    let kb = kb_with_id("2024");
    kb.migrate();
    kb.engine()
        .execute(Request::Move(MoveRequest {
            id: "2024".into(),
            new_rel_path: "sub/n2.md".into(),
            force: true,
            ..Default::default()
        }))
        .unwrap();
    let got = get(&kb, "2024");
    assert_eq!(got.path, "sub/n2.md");
    assert_eq!(got.meta_fields.unwrap().get("note"), Some(&json!("v")));
}

#[test]
fn commit_finds_a_deleted_file_by_its_numeric_id() {
    let kb = kb_with_id("2024");
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(&kb.root)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "t"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["add", "kb.yaml", "n1.md"]);
    git(&["commit", "-qm", "start"]);
    std::fs::remove_file(kb.root.join("n1.md")).unwrap();
    kb.engine()
        .execute(Request::Commit(CommitRequest {
            ids: vec!["2024".into()],
            message: "remove 2024".into(),
            kb: None,
            dry_run: false,
        }))
        .unwrap();
    assert_eq!(git(&["ls-files"]), "kb.yaml\n");
}

/// `fes migrate` reads the ledger to see whether a changed field may move. It must be the ledger of
/// the numeric id, not the one the path names.
#[test]
fn migrate_checks_a_changed_whole_field_against_the_ledger_of_the_numeric_id() {
    for (spelled, id) in IDS {
        let kb = Kb::new(&["log"], "log: [x, y]\n");
        kb.edit("id: n1", &format!("id: {spelled}"));
        kb.migrate();
        assert!(!kb.file().contains("log:"), "{}", kb.file());
        let ledger = kb.root.join(format!(".kb/meta/{id}.jsonl"));
        let records = std::fs::read_to_string(&ledger).unwrap();

        kb.write("log: [y]\n");
        kb.edit("id: n1", &format!("id: {spelled}"));
        let file = kb.file();
        let out = kb.migrate();
        assert_eq!(kb.file(), file, "id: {spelled}");
        assert_eq!(std::fs::read_to_string(&ledger).unwrap(), records);
        let warned = |w: &String| w.contains(&format!("'{id}'")) && w.contains("'log'");
        assert!(out.warnings.iter().any(warned), "{:?}", out.warnings);
    }
}

/// `n1.md` with `id: 2024` and `2024.md` without an `id:` are one id, so they share a ledger.
#[test]
fn migrate_moves_nothing_when_a_numeric_id_is_also_the_path_of_another_file() {
    let kb = kb_with_id("2024");
    let file = kb.file();
    let other = file.replace("id: 2024\n", "").replace("note: v", "note: w");
    std::fs::write(kb.root.join("2024.md"), &other).unwrap();
    let out = kb.migrate();
    assert_eq!(out.skipped.len(), 2, "{:?}", out.warnings);
    assert_eq!(kb.file(), file);
    let after = std::fs::read_to_string(kb.root.join("2024.md")).unwrap();
    assert_eq!(after, other);
    assert!(!kb.root.join(".kb/meta/2024.jsonl").exists());
}

/// Follows the hint of the finding in the next test.
#[test]
fn records_moved_from_the_ledger_of_the_path_are_read_and_restored() {
    let kb = Kb::new(&["note"], "note: v\n");
    let before = kb.file().replace("id: n1", "id: 2024");
    kb.migrate();
    kb.edit("id: n1", "id: 2024");
    let meta = kb.root.join(".kb/meta");
    std::fs::rename(meta.join("n1.jsonl"), meta.join("2024.jsonl")).unwrap();
    let got = get(&kb, "2024");
    assert_eq!(got.meta_fields.unwrap().get("note"), Some(&json!("v")));
    kb.inline();
    assert_eq!(kb.file(), before);
}

/// FeS2 once read `n1.md` with `id: 2024` as the entry `n1`, and wrote its records to `n1.jsonl`.
#[test]
fn lint_says_where_records_stored_under_the_path_belong() {
    let kb = Kb::new(&["note"], "note: v\n");
    kb.migrate();
    kb.edit("id: n1", "id: 2024");
    let meta = kb.root.join(".kb/meta");
    let numbered = kb.file().replace("id: 2024", "id: 77");
    std::fs::write(kb.root.join("My Note.md"), numbered).unwrap();
    std::fs::copy(meta.join("n1.jsonl"), meta.join("my-note.jsonl")).unwrap();
    std::fs::copy(meta.join("n1.jsonl"), meta.join("gone.jsonl")).unwrap();
    let Outcome::Lint(out) = kb
        .engine()
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Outcome::Lint");
    };
    for (ledger, live) in [
        ("n1", Some("2024")),
        ("my-note", Some("77")),
        ("gone", None),
    ] {
        let found = out
            .findings
            .iter()
            .find(|f| f.rule == "orphan_meta" && f.id.as_deref() == Some(ledger))
            .unwrap_or_else(|| panic!("{ledger}: {:?}", out.findings));
        let Some(live) = live else {
            assert_eq!(found.hint, None);
            continue;
        };
        let says = format!("id is '{live}'");
        assert!(found.message.contains(&says), "{}", found.message);
        let hint = found.hint.as_deref().unwrap();
        assert!(hint.contains(&format!("`{live}.jsonl`")), "{hint}");
        assert!(hint.contains("only the lines after the last"), "{hint}");
    }
}

/// The hint of the `orphan_meta` finding for the ledger `n1.jsonl`.
fn hint_for_n1(kb: &Kb) -> String {
    let Outcome::Lint(out) = kb
        .engine()
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Outcome::Lint");
    };
    let found = out
        .findings
        .into_iter()
        .find(|f| f.rule == "orphan_meta" && f.id.as_deref() == Some("n1"));
    found.unwrap().hint.unwrap()
}

/// Lines moved to the end would replace the newer `note`, and add old items to `log`.
#[test]
fn the_hint_names_the_fields_that_both_ledgers_hold() {
    let kb = Kb::new(
        &["note", "log", "extra"],
        "note: old\nlog: [x, y]\nextra: e\n",
    );
    kb.migrate();
    kb.write("note: new\nlog: [y]\n");
    kb.edit("id: n1", "id: 2024");
    kb.migrate();
    let hint = hint_for_n1(&kb);
    assert!(hint.contains("except those for `log`, `note`"), "{hint}");
    assert!(hint.contains("only the lines after the last"), "{hint}");
}

/// The records under the path belong to one of the two files, but both would read them.
#[test]
fn the_hint_does_not_move_records_to_an_id_that_two_files_have() {
    let kb = Kb::new(&["note"], "note: v\n");
    kb.migrate();
    kb.edit("id: n1", "id: 2024");
    let other = kb.file().replace("id: 2024\n", "");
    std::fs::write(kb.root.join("2024.md"), other).unwrap();
    let hint = hint_for_n1(&kb);
    assert!(hint.contains("2024.md, n1.md"), "{hint}");
    assert!(!hint.contains("Move the lines"), "{hint}");
}

/// Lint reports the unreadable ledger as `corrupt_meta`, and still checks everything else.
#[test]
fn the_hint_waits_for_a_ledger_that_cannot_be_read() {
    let kb = Kb::new(&["note"], "note: v\n");
    kb.migrate();
    kb.edit("id: n1", "id: 2024");
    std::fs::create_dir_all(kb.root.join(".kb/meta/2024.jsonl")).unwrap();
    let hint = hint_for_n1(&kb);
    assert!(hint.contains("cannot be read"), "{hint}");
    assert!(!hint.contains("Move the lines"), "{hint}");
}

/// `fes serve` reads an index that can be older than the files until its watcher catches up.
#[test]
fn lint_reports_a_file_that_stopped_being_text_since_the_last_sync() {
    let kb = Kb::new(&["note"], "note: v\n");
    kb.migrate();
    kb.edit("id: n1", "id: 2024");
    let engine = kb.engine();
    engine
        .execute(Request::Lint(LintRequest::default()))
        .unwrap();
    let session = engine.open_read_session().unwrap();
    std::fs::write(kb.root.join("n1.md"), b"---\nid: 2024\ntitle: \xff\n---\n").unwrap();
    let Outcome::Lint(out) = session
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Outcome::Lint");
    };
    let rules: Vec<_> = out.findings.iter().map(|f| f.rule.as_str()).collect();
    assert!(rules.contains(&"frontmatter_syntax"), "{rules:?}");
    assert!(rules.contains(&"orphan_meta"), "{rules:?}");
}
