#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes migrate` only appends to a ledger: a line already there keeps its bytes, also one that
//! cannot be read (ADR-0055 3.2, "Append-only").

use crate::meta_inline_markers::{frontmatter, Kb};
use crate::sources_that_share_a_url::{record_of_s1, WITH_ID};
use fes2_engine::Engine;
use fes2_model::{EntryProjection, GetRequest, MigrateRequest, Outcome, Request};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const TORN_DELETE: &str = "{\"verdict\":\"deleted\",torn\n";

fn append(kb: &Kb, bytes: &[u8]) {
    let path = kb.root.join(".kb/meta/n1.jsonl");
    let mut raw = std::fs::read(&path).unwrap();
    raw.extend_from_slice(bytes);
    std::fs::write(path, raw).unwrap();
}

fn meta(got: &EntryProjection) -> Value {
    json!(got.meta_fields.clone().unwrap_or_default())
}

#[test]
fn a_torn_deletion_marker_stays_and_keeps_older_records_out_of_force() {
    let kb = Kb::new(&["note"], "note: old\n");
    kb.migrate();
    append(&kb, TORN_DELETE.as_bytes());
    assert_eq!(meta(&kb.get()), json!({}));
    let ledger = kb.ledger();

    kb.declare(&["note", "n2"]);
    kb.write("n2: new\n");
    kb.migrate();
    assert!(kb.ledger().starts_with(&ledger), "{}", kb.ledger());
    assert_eq!(meta(&kb.get()), json!({"n2": "new"}));
}

/// The record before the marker no longer gives the value, so the value needs a new one.
#[test]
fn a_value_written_again_after_a_torn_deletion_marker_is_recorded_again() {
    for (field, value) in [
        ("note: same\n", json!("same")),
        ("note: [x]\n", json!(["x"])),
    ] {
        let kb = Kb::new(&["note"], field);
        kb.migrate();
        append(&kb, TORN_DELETE.as_bytes());
        let ledger = kb.ledger();
        kb.write(field);
        kb.migrate();
        assert!(!kb.file().contains("note:"), "{}", kb.file());
        assert!(kb.ledger().starts_with(&ledger), "{}", kb.ledger());
        assert_eq!(meta(&kb.get()), json!({"note": value}));
    }
}

#[test]
fn lines_that_are_not_records_or_not_utf_8_keep_their_bytes() {
    let kb = Kb::new(&["note"], "note: old\n");
    kb.migrate();
    append(&kb, b"\n{torn\n{\"id\":\"x\"}\n\xff\xfe\n  {\"a\": 1}");
    let path = kb.root.join(".kb/meta/n1.jsonl");
    let before = std::fs::read(&path).unwrap();
    kb.write("note: new\n");
    kb.migrate();
    let after = std::fs::read(&path).unwrap();
    assert!(after.starts_with(&[&before[..], b"\n"].concat()));
    assert_eq!(meta(&kb.get()), json!({"note": "new"}));
}

#[test]
fn a_value_moved_again_under_another_hash_supersedes_its_record() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m1\n  a: 1\n");
    kb.migrate();
    let ledger = kb.ledger();
    kb.write("prov:\n  model: m2\n  a: 1\n");
    kb.migrate();
    assert!(kb.ledger().starts_with(&ledger), "{}", kb.ledger());
    let records = kb.records();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["supersedes"], records[0]["id"]);
    assert_ne!(records[1]["id"], records[0]["id"]);
    kb.assert_nothing_stale();
    assert_eq!(meta(&kb.get()), json!({"prov": {"model": "m2", "a": 1}}));

    // The record that replaced it is reused like any other.
    let ledger = kb.ledger();
    kb.write("prov:\n  model: m2\n  a: 1\n");
    kb.migrate();
    assert_eq!(kb.ledger(), ledger);
}

struct Out<'a> {
    kb: &'a Kb,
    dir: PathBuf,
}

impl<'a> Out<'a> {
    fn new(kb: &'a Kb) -> Self {
        let dir = kb.root.with_file_name("out");
        Self { kb, dir }
    }

    fn ledger(&self) -> String {
        std::fs::read_to_string(self.dir.join(".kb/meta/n1.jsonl")).unwrap_or_default()
    }

    /// Migrates into the directory and checks that the ledger there only grew.
    fn migrate(&self, inline: bool) {
        let before = self.ledger();
        self.kb.migrate_with(MigrateRequest {
            out: Some(self.dir.clone()),
            inline,
            ..Default::default()
        });
        let after = self.ledger();
        assert!(
            after.starts_with(&before),
            "before:\n{before}\nafter:\n{after}"
        );
        let ids: Vec<Value> = after
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].clone())
            .collect();
        let unique: std::collections::BTreeSet<&str> =
            ids.iter().filter_map(Value::as_str).collect();
        assert_eq!(unique.len(), ids.len(), "an id repeats:\n{after}");
    }

    fn get(&self) -> EntryProjection {
        get_at(&self.dir, &self.kb.cache)
    }
}

fn get_at(root: &Path, cache: &Path) -> EntryProjection {
    let Outcome::Entry(got) = Engine::new(root)
        .with_cache_dir(cache)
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

#[test]
fn an_output_directory_used_again_only_gains_lines() {
    let kb = Kb::new(
        &["log", "prov.a"],
        "log: [x, y]\nprov:\n  model: m\n  a: 1\n  b: 2\n",
    );
    kb.migrate();
    let want = meta(&kb.get());
    let out = Out::new(&kb);
    out.migrate(false);
    for _ in 0..3 {
        out.migrate(true);
        let raw = std::fs::read_to_string(out.dir.join("n1.md")).unwrap();
        assert_eq!(frontmatter(&raw)["log"], json!(["x", "y"]));
        let view = out.get().kb_meta.unwrap();
        assert!(view.both.is_empty() && view.stale.is_empty(), "{view:?}");
        out.migrate(false);
        assert_eq!(meta(&out.get()), want);
        assert!(out.get().meta_field_stale.is_empty());
    }
}

/// The output gives a value again in its own record, and the source's marker names only the first.
#[test]
fn a_value_the_source_retires_later_leaves_the_output_too() {
    for (declared, fields, without, want) in [
        ("note", "note: old\n", "", json!({})),
        ("log", "log: [x, y]\n", "log: [y]\n", json!({"log": ["y"]})),
        (
            "prov.a",
            "prov:\n  model: m\n  a: 1\n",
            "prov:\n  model: m\n",
            json!({"prov": {"model": "m"}}),
        ),
        (
            "sources[].verified",
            "sources:\n  - url: https://example.org/1\n    verified: true\n",
            "sources:\n  - url: https://example.org/1\n",
            json!({"sources": [{"url": "https://example.org/1"}]}),
        ),
    ] {
        let kb = Kb::new(&[declared], fields);
        kb.migrate();
        let out = Out::new(&kb);
        out.migrate(true);
        out.migrate(false);
        kb.inline();
        kb.write(without);
        kb.migrate();
        out.migrate(false);
        assert_eq!(meta(&out.get()), want, "{declared}");
        assert_eq!(meta(&kb.get()), want, "{declared}");
        let ledger = out.ledger();
        out.migrate(false);
        assert_eq!(out.ledger(), ledger, "{declared}");
    }
}

#[test]
fn a_value_replaced_by_hand_in_the_source_leaves_the_output_too() {
    let kb = Kb::new(&["log"], "log: [x, y]\n");
    kb.migrate();
    let out = Out::new(&kb);
    out.migrate(true);
    out.migrate(false);
    let mut records = kb.records();
    let mut new = records[0].clone();
    new["id"] = json!("by-hand");
    new["supersedes"] = records[0]["id"].clone();
    new["data"]["value"] = json!("x2");
    records.push(new);
    kb.write_ledger(&records);
    out.migrate(false);
    assert_eq!(meta(&out.get()), json!({"log": ["y", "x2"]}));
}

/// Equal items have equal records, so each needs its own one in the output.
#[test]
fn a_repeated_list_item_added_later_reaches_an_output_used_before() {
    for (first, second, want) in [
        ("log: [x]\n", "log: [x, x]\n", json!(["x", "x"])),
        ("log: [y, y]\n", "log: [y, y, y]\n", json!(["y", "y", "y"])),
    ] {
        let kb = Kb::new(&["log"], first);
        kb.migrate();
        let out = Out::new(&kb);
        out.migrate(true);
        out.migrate(false);
        kb.write(second);
        kb.migrate();
        out.migrate(false);
        assert_eq!(meta(&out.get())["log"], want);
        let ledger = out.ledger();
        out.migrate(false);
        assert_eq!(out.ledger(), ledger);
    }
}

/// Here the output's own record comes from a second move there, not from an inline.
#[test]
fn a_value_moved_again_in_the_output_leaves_it_when_the_source_retires_it() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m1\n  a: 1\n");
    let out = Out::new(&kb);
    out.migrate(false);
    let file = kb.file();
    kb.migrate();
    let ledger = kb.ledger();
    std::fs::remove_dir_all(kb.root.join(".kb")).unwrap();
    std::fs::write(kb.root.join("n1.md"), file.replace("m1", "m2")).unwrap();
    out.migrate(false);
    assert_eq!(out.ledger().lines().count(), 2);

    std::fs::create_dir_all(kb.root.join(".kb/meta")).unwrap();
    std::fs::write(kb.root.join(".kb/meta/n1.jsonl"), ledger).unwrap();
    kb.write("prov:\n  model: m1\n");
    kb.inline();
    kb.write("prov:\n  model: m1\n");
    out.migrate(false);
    assert_eq!(meta(&out.get()), json!({"prov": {"model": "m1"}}));
    assert!(out.get().meta_field_stale.is_empty());
}

/// Each run undoes and repeats the same steps, so a second one must have nothing to add.
#[test]
fn migrating_again_with_no_change_adds_nothing_to_the_output() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 1\n  b: 2\n");
    kb.migrate();
    let out = Out::new(&kb);
    for (inline, declared) in [
        (false, &["prov.a"][..]),
        (false, &["prov.a", "prov.b"]),
        (true, &["prov.a"]),
    ] {
        kb.declare(declared);
        out.migrate(inline);
        out.migrate(inline);
        let ledger = out.ledger();
        out.migrate(inline);
        assert_eq!(out.ledger(), ledger, "inline: {inline}, {declared:?}");
    }
}

#[test]
fn a_hash_that_changed_in_the_source_reaches_the_output_as_a_new_record() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m1\n  a: 1\n");
    kb.migrate();
    let out = Out::new(&kb);
    out.migrate(false);
    // An earlier release changed the hash of the record itself.
    let mut records = kb.records();
    let bare = json!({"model": "m2"});
    records[0]["value_hash"] = json!(fes2_model::compute_field_value_hash("prov", &bare).unwrap());
    kb.write_ledger(&records);
    kb.write("prov:\n  model: m2\n");
    out.migrate(false);
    assert_eq!(meta(&out.get())["prov"]["a"], 1);
    assert!(out.get().meta_field_stale.is_empty());
    let ledger = out.ledger();
    out.migrate(false);
    assert_eq!(out.ledger(), ledger);
}

/// The marker goes to the end of the output's ledger, so values after it must be given again.
#[test]
fn a_deletion_in_the_source_does_not_take_the_values_written_after_it() {
    let kb = Kb::new(&["log"], "log: [x]\n");
    let out = Out::new(&kb);
    out.migrate(false);
    kb.migrate();
    let mut records = kb.records();
    let mut again = records[0].clone();
    again["id"] = json!("again");
    records.insert(
        0,
        json!({
            "id": "d-1", "ts": "2026-02-02T09:00:00Z", "author": "a", "kind": "work_log",
            "target": "entry", "note": "deleted", "verdict": "deleted", "data": {"tombstone": true}
        }),
    );
    records.push(again);
    records.remove(1);
    kb.write_ledger(&records);
    assert_eq!(meta(&kb.get()), json!({"log": ["x"]}));
    out.migrate(false);
    assert_eq!(meta(&out.get()), json!({"log": ["x"]}));
}

/// Pyrite names a source only by its URL, also when it has an `id:`. Such a record still replaces an
/// earlier one that names the `id:`, so it must stay after it in the output.
#[test]
fn a_later_check_that_names_the_source_in_another_way_still_wins_in_the_output() {
    let by = "sources[].verified_by";
    for (first, second) in [(Some("s1"), None), (None, Some("s1")), (None, None)] {
        let kb = Kb::new(
            &["sources[].verified"],
            "sources:\n  - id: s1\n    title: A\n    url: https://example.org/a\n",
        );
        kb.write_ledger(&[
            record_of_s1("r-1", first, json!({"verified": true, "verified_by": "x"})),
            record_of_s1("r-2", second, json!({"verified_by": "y"})),
        ]);
        let out = Out::new(&kb);
        out.migrate(false);
        // Only `verified` is declared, so this retires the first record and keeps the second.
        out.migrate(true);
        kb.declare(&["sources[].verified", by]);
        out.migrate(false);
        let got = meta(&out.get())["sources"][0].clone();
        assert_eq!(
            got["verified_by"],
            "y",
            "{first:?} {second:?}\n{}",
            out.ledger()
        );
        assert_eq!(got["verified"], true, "{first:?} {second:?}");
        assert_eq!(got, meta(&kb.get())["sources"][0]);
        let ledger = out.ledger();
        out.migrate(false);
        assert_eq!(out.ledger(), ledger);
    }
}

/// The output records the move again after the later check, so the source retires both records.
#[test]
fn a_check_moved_again_behind_a_later_one_leaves_the_output_when_the_source_retires_it() {
    for item_id in [None, Some("s1")] {
        let in_file = format!("{WITH_ID}    verified: true\n");
        let kb = Kb::new(&["sources[].verified"], &in_file);
        let out = Out::new(&kb);
        out.migrate(false);
        std::fs::create_dir_all(kb.root.join(".kb/meta")).unwrap();
        kb.write_ledger(&[record_of_s1("r-1", item_id, json!({"verified_by": "y"}))]);
        out.migrate(false);
        assert_eq!(meta(&out.get())["sources"][0]["verified"], true);

        kb.migrate();
        kb.inline();
        kb.write(WITH_ID);
        out.migrate(false);
        let got = meta(&out.get())["sources"][0].clone();
        assert_eq!(got.get("verified"), None, "{item_id:?}\n{}", out.ledger());
        let ledger = out.ledger();
        out.migrate(false);
        assert_eq!(out.ledger(), ledger);
    }
}
