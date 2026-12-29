#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes meta inline` marks the records it writes back, and `fes migrate` matches only records
//! still in force (ADR-0055 3.2, rules 2 and 4).

use fes2_engine::Engine;
use fes2_model::{
    EntryProjection, GetRequest, MetaInlineOutcome, MetaInlineRequest, MigrateOutcome,
    MigrateRequest, Outcome, Request,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use tempfile::TempDir;

struct Kb {
    _tmp: TempDir,
    root: PathBuf,
    cache: PathBuf,
}

impl Kb {
    fn new(declared: &[&str], fields: &str) -> Self {
        let tmp = TempDir::new().unwrap();
        let (root, cache) = (tmp.path().join("kb"), tmp.path().join("cache"));
        std::fs::create_dir_all(&root).unwrap();
        let kb = Self {
            _tmp: tmp,
            root,
            cache,
        };
        kb.declare(declared);
        kb.write(fields);
        kb
    }

    fn declare(&self, declared: &[&str]) {
        let list: String = declared
            .iter()
            .map(|d| format!("      - \"{d}\"\n"))
            .collect();
        std::fs::write(
            self.root.join("kb.yaml"),
            format!("version: 1\nmeta_format_version: 1\nname: marks\ntypes:\n  note:\n    meta_fields:\n{list}"),
        )
        .unwrap();
    }

    fn write(&self, fields: &str) {
        std::fs::write(
            self.root.join("n1.md"),
            format!("---\nid: n1\ntype: note\ntitle: Note\n{fields}---\nBody.\n"),
        )
        .unwrap();
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.root.join("n1.md")).unwrap()
    }

    fn edit(&self, from: &str, to: &str) {
        let raw = self.file();
        assert!(raw.contains(from), "'{from}' not in:\n{raw}");
        std::fs::write(self.root.join("n1.md"), raw.replace(from, to)).unwrap();
    }

    fn ledger(&self) -> String {
        std::fs::read_to_string(self.root.join(".kb/meta/n1.jsonl")).unwrap_or_default()
    }

    fn records(&self) -> Vec<Value> {
        self.ledger()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn write_ledger(&self, records: &[Value]) {
        std::fs::create_dir_all(self.root.join(".kb/meta")).unwrap();
        let lines: String = records.iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(self.root.join(".kb/meta/n1.jsonl"), lines).unwrap();
    }

    fn engine(&self) -> Engine {
        Engine::new(&self.root).with_cache_dir(&self.cache)
    }

    fn migrate_with(&self, req: MigrateRequest) -> MigrateOutcome {
        let Outcome::Migrate(out) = self
            .engine()
            .execute(Request::Migrate(MigrateRequest {
                source: self.root.clone(),
                force: true,
                ..req
            }))
            .unwrap()
        else {
            panic!("expected Outcome::Migrate");
        };
        out
    }

    fn migrate(&self) -> MigrateOutcome {
        self.migrate_with(MigrateRequest {
            in_place: true,
            ..Default::default()
        })
    }

    fn inline_with(&self, req: MetaInlineRequest) -> MetaInlineOutcome {
        let Outcome::MetaInline(out) = self.engine().execute(Request::MetaInline(req)).unwrap()
        else {
            panic!("expected Outcome::MetaInline");
        };
        out
    }

    fn inline(&self) -> MetaInlineOutcome {
        self.inline_with(MetaInlineRequest::default())
    }

    fn get(&self) -> EntryProjection {
        let Outcome::Entry(got) = self
            .engine()
            .execute(Request::Get(GetRequest {
                id: "n1".into(),
                with_meta_fields: true,
                ..Default::default()
            }))
            .unwrap()
        else {
            panic!("expected Outcome::Entry");
        };
        *got
    }

    fn assert_nothing_stale(&self) {
        let got = self.get();
        assert!(
            got.meta_field_stale.is_empty(),
            "{:?}",
            got.meta_field_stale
        );
        let view = got.kb_meta.unwrap();
        assert!(view.stale.is_empty(), "{view:?}");
        assert!(view.both.is_empty(), "{view:?}");
    }
}

fn frontmatter(raw: &str) -> Value {
    let parsed = fes2_patch::parse_entry_lenient(raw, "n1").unwrap();
    serde_json::to_value(parsed.fields).unwrap()
}

fn moved(id: &str, sub: &str, value: Value, mapping: &Value) -> Value {
    json!({
        "id": id, "ts": "2026-02-01T09:00:00Z", "author": "fes-migrate", "kind": "comment",
        "target": "field:prov", "note": format!("Moved declared sub-key prov.{sub}"),
        "value_hash": fes2_model::compute_field_value_hash("prov", mapping).unwrap(),
        "data": {"source_key": format!("prov.{sub}"), "subkey": sub, "value": value}
    })
}

#[test]
fn case_1_a_value_that_returns_is_the_one_restored() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n");
    for (from, to) in [("a: 0.9", "a: 0.5"), ("a: 0.5", "a: 0.9")] {
        kb.migrate();
        kb.inline();
        kb.edit(from, to);
    }
    kb.migrate();
    assert!(!kb.file().contains("a: "), "{}", kb.file());
    assert_eq!(kb.get().meta_fields.unwrap()["prov"]["a"], 0.9);
    kb.inline();
    assert!(kb.file().contains("a: 0.9"), "{}", kb.file());

    let ids: std::collections::BTreeSet<String> = kb
        .records()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        ids.len(),
        kb.records().len(),
        "ids repeat:\n{}",
        kb.ledger()
    );
}

#[test]
fn a_value_that_returns_without_an_inline_between_is_the_one_restored() {
    for (declared, with) in [
        ("prov.a", "prov:\n  model: m\n  a: VALUE\n"),
        (
            "sources[].verified_by",
            "sources:\n  - url: https://example.org/1\n    verified_by: VALUE\n",
        ),
        ("review_note", "review_note: VALUE\n"),
    ] {
        let kb = Kb::new(&[declared], &with.replace("VALUE", "one"));
        kb.migrate();
        kb.write(&with.replace("VALUE", "two"));
        kb.migrate();
        kb.write(&with.replace("VALUE", "one"));
        let before = frontmatter(&kb.file());
        kb.migrate();
        kb.inline();
        assert_eq!(frontmatter(&kb.file()), before, "{declared}");
    }
}

#[test]
fn case_2_a_mismatch_is_reported_when_the_file_holds_the_sub_key() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m2\n  a: 0.5\n");
    kb.write_ledger(&[moved("r-1", "a", json!(0.9), &json!({"model": "m1"}))]);
    let stale = kb.get().meta_field_stale;
    assert_eq!(stale.len(), 1, "{stale:?}");
    assert_eq!(stale[0].record_id, "r-1");

    let out = kb.inline();
    assert_eq!(out.stale_records.len(), 1, "{out:?}");
    assert_eq!(kb.records().len(), 1, "a stale record is not inlined");
}

#[test]
fn case_3_a_sub_key_no_longer_declared_is_not_stranded() {
    let original = "prov:\n  model: m\n  a: 0.9\n  b: note\n";
    let kb = Kb::new(&["prov.a", "prov.b"], original);
    let before = frontmatter(&kb.file());
    kb.migrate();
    kb.declare(&["prov.a"]);
    kb.inline();
    assert!(!kb.file().contains("b: note"), "{}", kb.file());

    kb.declare(&["prov.a", "prov.b"]);
    kb.assert_nothing_stale();
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert_eq!(frontmatter(&kb.file()), before);
}

#[test]
fn case_4_a_deleted_mapping_does_not_return() {
    let kb = Kb::new(&["prov.a"], "");
    kb.write_ledger(&[moved("r-1", "a", json!(0.9), &json!({}))]);
    kb.inline();
    assert!(kb.file().contains("prov:\n  a: 0.9\n"), "{}", kb.file());
    kb.write("");
    let out = kb.inline();
    assert_eq!(out.entries_updated, 0, "{out:?}");
    assert!(!kb.file().contains("prov"), "{}", kb.file());
}

const EVERY_SHAPE: &[&str] = &[
    "log",
    "audit",
    "review_note",
    "sources[].verified",
    "sources[].verified_date",
    "claims[].outcome",
    "prov.a",
    "prov.deep.b",
];
const EVERY_SHAPE_FIELDS: &str = "log:\n  - same\n  - same\n  - other\naudit:\n  by: lead\nreview_note: checked\nsources:\n  - url: https://example.org/1\n    verified: true\n    verified_date: 2026-02-01\n  - url: https://example.org/2\n    verified: false\nclaims:\n  - id: c1\n    assertion: It rose.\n    outcome: supported\nprov:\n  model: m\n  a: 0.9\n  deep:\n    b: x\n";

#[test]
fn inline_twice_changes_nothing_and_reports_nothing_stale() {
    let kb = Kb::new(EVERY_SHAPE, EVERY_SHAPE_FIELDS);
    kb.migrate();
    let first = kb.inline();
    assert_eq!(first.entries_updated, 1);
    assert!(first.stale_records.is_empty(), "{first:?}");
    kb.assert_nothing_stale();
    let (file, ledger) = (kb.file(), kb.ledger());
    assert_eq!(ledger.matches("\"verdict\":\"inlined\"").count(), 1);

    let again = kb.inline();
    assert_eq!(again.entries_updated, 0);
    assert!(again.stale_records.is_empty(), "{again:?}");
    assert_eq!((kb.file(), kb.ledger()), (file, ledger));
}

#[test]
fn migrate_inline_migrate_returns_every_value() {
    let kb = Kb::new(EVERY_SHAPE, EVERY_SHAPE_FIELDS);
    let before = frontmatter(&kb.file());
    for round in 0..3 {
        kb.migrate();
        assert!(!kb.file().contains("verified"), "round {round}");
        let got = kb.get();
        assert!(got.meta_field_stale.is_empty(), "round {round}");
        let mut seen = frontmatter(&kb.file());
        for (field, value) in got.meta_fields.unwrap() {
            seen[field] = value;
        }
        assert_eq!(seen, before, "read after migrate, round {round}");
        kb.inline();
        assert_eq!(frontmatter(&kb.file()), before, "inline, round {round}");
    }
}

#[test]
fn an_item_record_keeps_the_sub_keys_inline_did_not_write_back() {
    let both = ["sources[].verified", "sources[].verified_date"];
    let kb = Kb::new(
        &both,
        "sources:\n  - url: https://example.org/1\n    verified: true\n    verified_date: 2026-02-01\n",
    );
    let before = frontmatter(&kb.file());
    kb.migrate();
    let old = kb.records()[0]["id"].clone();
    kb.declare(&both[..1]);
    kb.inline();
    let last = kb.records().pop().unwrap();
    assert_eq!(last["supersedes"], old);
    assert_eq!(last["data"].get("verified"), None);
    assert_eq!(last["data"]["verified_date"], "2026-02-01");

    kb.declare(&both);
    kb.assert_nothing_stale();
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

/// Earlier releases wrote no marker, and a run can stop after it writes the entry file.
#[test]
fn inline_marks_records_whose_values_are_already_back() {
    let bare = json!({"model": "m"});
    let kb = Kb::new(&["prov.a", "prov.b"], "prov:\n  model: m\n  a: 0.9\n");
    kb.write_ledger(&[
        moved("r-1", "a", json!(0.9), &bare),
        moved("r-2", "b", json!("note"), &bare),
    ]);
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert!(kb.file().contains("b: note"), "{}", kb.file());
    kb.assert_nothing_stale();
    let ledger = kb.ledger();
    assert_eq!(kb.inline().entries_updated, 0);
    assert_eq!(kb.ledger(), ledger);
}

#[test]
fn inline_marks_nothing_the_file_overrides_with_another_value() {
    let kb = Kb::new(&["review_note"], "review_note: mine\n");
    kb.write_ledger(&[json!({
        "id": "r-1", "ts": "2026-02-01T09:00:00Z", "author": "a", "kind": "pass_log",
        "target": "entry", "note": "",
        "data": {"source_key": "review_note", "shape": "value", "value": "theirs"}
    })]);
    let ledger = kb.ledger();
    kb.inline();
    assert_eq!(kb.ledger(), ledger);
    assert!(kb.file().contains("review_note: mine"));
}

#[test]
fn moving_a_second_sub_key_keeps_the_first_in_force() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n  b: note\n");
    let before = frontmatter(&kb.file());
    kb.migrate();
    kb.declare(&["prov.a", "prov.b"]);
    kb.migrate();
    assert!(kb.get().meta_field_stale.is_empty(), "{}", kb.ledger());
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

#[test]
fn an_undeclared_sub_key_survives_inline_then_migrate() {
    let kb = Kb::new(
        &["prov.a", "prov.b"],
        "prov:\n  model: m\n  a: 0.9\n  b: note\n",
    );
    let before = frontmatter(&kb.file());
    kb.migrate();
    kb.declare(&["prov.a"]);
    kb.inline();
    kb.migrate();
    kb.declare(&["prov.a", "prov.b"]);
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

#[test]
fn migrate_records_a_value_again_for_an_entry_created_again() {
    let kb = Kb::new(&["review_note"], "review_note: checked\n");
    kb.migrate();
    let mut records = kb.records();
    records.push(json!({
        "id": "d-1", "ts": "2026-02-02T09:00:00Z", "author": "a", "kind": "work_log",
        "target": "entry", "note": "deleted", "verdict": "deleted", "data": {"tombstone": true}
    }));
    kb.write_ledger(&records);
    kb.write("review_note: checked\n");
    kb.migrate();
    assert_eq!(kb.get().meta_fields.unwrap()["review_note"], "checked");
}

#[test]
fn migrate_inline_marks_the_ledger_it_writes_and_leaves_the_source_alone() {
    let kb = Kb::new(EVERY_SHAPE, EVERY_SHAPE_FIELDS);
    let before = frontmatter(&kb.file());
    kb.migrate();
    let source_ledger = kb.ledger();
    let dest = kb.root.parent().unwrap().join("out");
    kb.migrate_with(MigrateRequest {
        out: Some(dest.clone()),
        inline: true,
        ..Default::default()
    });
    assert_eq!(kb.ledger(), source_ledger);
    let ledger = std::fs::read_to_string(dest.join(".kb/meta/n1.jsonl")).unwrap();
    assert!(ledger.starts_with(&source_ledger));
    assert_eq!(ledger.matches("\"verdict\":\"inlined\"").count(), 1);
    let raw = std::fs::read_to_string(dest.join("n1.md")).unwrap();
    assert_eq!(frontmatter(&raw), before);

    kb.migrate_with(MigrateRequest {
        in_place: true,
        inline: true,
        ..Default::default()
    });
    kb.assert_nothing_stale();
}

#[test]
fn an_inline_dry_run_writes_neither_file_nor_ledger() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n");
    kb.migrate();
    let state = (kb.file(), kb.ledger());
    let out = kb.inline_with(MetaInlineRequest {
        dry_run: true,
        ..Default::default()
    });
    assert_eq!(out.entries_updated, 1);
    assert_eq!(out.meta_records_written, 1);
    assert_eq!((kb.file(), kb.ledger()), state);
}

/// A damaged line and a missing last newline stay as they are; inline only appends.
#[test]
fn inline_appends_to_the_ledger_without_rewriting_it() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n");
    kb.migrate();
    let damaged = format!("{{torn\n{}", kb.ledger().trim_end());
    std::fs::write(kb.root.join(".kb/meta/n1.jsonl"), &damaged).unwrap();
    kb.inline();
    assert!(
        kb.ledger().starts_with(&format!("{damaged}\n")),
        "{}",
        kb.ledger()
    );
    kb.assert_nothing_stale();
}
