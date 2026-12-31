#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes patch --set` from a list read earlier does not write the check of an edited item.

use crate::meta_inline_markers::Kb;
use crate::sources_that_share_a_url::{record, record_of_s1, set_sources, TWO, URL, WITH_ID};
use fes2_model::compute_item_value_hash;
use serde_json::{json, Value};

const C: &str = "  - title: C\n    url: https://example.org/c\n";

fn record_of_c(id: &str) -> Value {
    let c = json!({"title": "C", "url": "https://example.org/c"});
    let mut rec = record(id, "checker", 1, "C");
    rec["source_ref"] = c["url"].clone();
    rec["value_hash"] = json!(compute_item_value_hash("sources", &c).unwrap());
    rec
}

/// Patches `lists` in turn. No patch may write a check into the file.
fn assert_no_check_written(kb: &Kb, lists: &[Value], case: &str) {
    for (step, list) in lists.iter().enumerate() {
        set_sources(kb, list.clone()).unwrap();
        let file = kb.file();
        assert!(!file.contains("verified"), "{case}, patch {step}:\n{file}");
    }
}

/// `list` with `key` of the source at `idx` set to `value`.
fn with(list: &Value, idx: usize, key: &str, value: &str) -> Value {
    let mut list = list.clone();
    list[idx][key] = json!(value);
    list
}

/// A caller reads `meta_fields` once, edits the checked source, and patches again from that list.
#[test]
fn a_later_patch_from_the_same_list_does_not_write_the_check_of_an_edited_source() {
    let new_url = "https://example.org/new";
    for item_id in [None, Some("s1")] {
        for (key, value) in [("title", "changed"), ("url", new_url)] {
            let start = || {
                let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{C}"));
                kb.write_ledger(&[record_of_s1("r-1", item_id, json!({"verified": true}))]);
                let read = kb.get().meta_fields.unwrap()["sources"].clone();
                assert_eq!(read[0]["verified"], true);
                (kb, with(&read, 0, key, value))
            };
            let (_, first) = start();
            let mut reordered = first.clone();
            reordered.as_array_mut().unwrap().reverse();
            for (name, second) in [
                ("the same patch", first.clone()),
                ("the other source edited", with(&first, 1, "title", "C2")),
                ("reordered", reordered),
                ("a new title", with(&first, 0, "title", "again")),
                ("a new url", with(&first, 0, "url", "https://example.org/2")),
            ] {
                let case = format!("item_id {item_id:?}, {key} edited, then {name}");
                let (kb, _) = start();
                assert_no_check_written(&kb, &[first.clone(), second], &case);
            }
        }
    }
}

#[test]
fn a_later_patch_does_not_write_the_check_of_an_edited_source_without_an_id() {
    let kb = Kb::new(
        &["sources[].verified"],
        TWO.split("  - title: B").next().unwrap(),
    );
    kb.write_ledger(&[record("r-1", "checker", 0, "A")]);
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    let first = with(&read, 0, "title", "changed");
    assert_no_check_written(&kb, &[first.clone(), first], "no id");
}

/// The source beside it has the old URL, so the record still finds a source, but the wrong one.
#[test]
fn a_later_patch_does_not_write_the_check_when_another_source_has_the_old_url() {
    let b = "  - id: s2\n    title: B\n    url: https://example.org/a\n";
    let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{b}"));
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true}))]);
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    let first = with(&read, 0, "url", "https://example.org/new");
    assert_no_check_written(&kb, &[first.clone(), first], "shared url");
}

/// Only a value that a record gave is a copy. Other values are the caller's own.
#[test]
fn a_patch_keeps_checks_that_are_in_force_in_the_file_or_new() {
    let fields = &["sources[].verified", "sources[].verified_by"];
    let set = |kb: &Kb, values: Value| {
        let mut item = json!({"id": "s1", "title": "A", "url": URL});
        item.as_object_mut()
            .unwrap()
            .extend(values.as_object().unwrap().clone());
        set_sources(kb, json!([item])).unwrap();
        kb.file()
    };
    // In force.
    let kb = Kb::new(fields, WITH_ID);
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true}))]);
    assert!(set(&kb, json!({"verified": true})).contains("verified: true"));

    // The record is stale, but the file has the value, or no record gave it.
    let mut stale = record_of_s1("r-1", None, json!({"verified": true}));
    stale["value_hash"] = record("r", "", 0, "old")["value_hash"].clone();
    let kb = Kb::new(fields, &format!("{WITH_ID}    verified: true\n"));
    kb.write_ledger(std::slice::from_ref(&stale));
    let file = set(&kb, json!({"verified": true, "verified_by": "me"}));
    assert!(file.contains("verified: true"), "{file}");
    assert!(file.contains("verified_by: me"), "{file}");

    // A record of the source beside it does not make a new value a copy.
    let kb = Kb::new(fields, &format!("{WITH_ID}{C}"));
    kb.write_ledger(&[record_of_c("r-c")]);
    let c_item = json!({"title": "C", "url": "https://example.org/c"});
    let s1 = json!({"id": "s1", "title": "A", "url": URL, "verified": true});
    set_sources(&kb, json!([s1, c_item])).unwrap();
    assert!(kb.file().contains("verified: true"), "{}", kb.file());
}

/// The record was superseded, or its source removed, before the caller patched from the old list.
#[test]
fn a_patch_does_not_write_a_check_that_was_retired_or_whose_source_was_removed() {
    let mut retire = record("r-2", "checker", 0, "C");
    retire["source_ref"] = json!("https://example.org/c");
    retire["supersedes"] = json!("r-1");
    let r1 = record_of_s1("r-1", None, json!({"verified": true}));
    for (fields, ledger) in [
        (WITH_ID, vec![r1.clone(), retire]),
        ("sources: []\n", vec![r1.clone()]),
        ("", vec![r1]),
    ] {
        let kb = Kb::new(&["sources[].verified"], fields);
        kb.write_ledger(&ledger);
        let edited = json!([{"id": "s1", "title": "changed", "url": URL, "verified": true}]);
        assert_no_check_written(&kb, &[edited.clone(), edited], fields);
    }
}

/// The first patch changed the URL, so the record finds no source. The second drops the `id:` too.
#[test]
fn a_patch_that_also_drops_the_id_does_not_write_the_check() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true}))]);
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    let first = with(&read, 0, "url", "https://example.org/new");
    let mut second = first.clone();
    second[0].as_object_mut().unwrap().remove("id");
    assert_no_check_written(&kb, &[first, second], "id dropped");
}

/// The record is about C, also when the same patch edits C.
#[test]
fn a_new_check_is_kept_when_the_same_patch_edits_the_checked_source_beside_it() {
    let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{C}"));
    kb.write_ledger(&[record_of_c("r-c")]);
    let s1 = json!({"id": "s1", "title": "A", "url": URL, "verified": true});
    let c = json!({"title": "C2", "url": "https://example.org/c", "verified": true});
    set_sources(&kb, json!([s1, c])).unwrap();
    assert_eq!(
        kb.file().matches("verified: true").count(),
        1,
        "{}",
        kb.file()
    );
    assert!(kb.file().find("verified").unwrap() < kb.file().find("C2").unwrap());
}

/// A value in the file wins over the ledger, so an older value must not hide the current one.
#[test]
fn a_patch_does_not_write_a_value_that_a_later_record_replaced() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let r1 = record_of_s1("r-1", None, json!({"verified": true}));
    let r2 = record_of_s1("r-2", None, json!({"verified": false}));
    kb.write_ledger(std::slice::from_ref(&r1));
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    kb.write_ledger(&[r1, r2]);
    assert_no_check_written(&kb, &[read], "replaced");
    assert_eq!(
        kb.get().meta_fields.unwrap()["sources"][0]["verified"],
        false
    );
}

/// An edit of C leaves its record without a source. The record still says which one it was about.
#[test]
fn a_first_check_is_kept_while_the_record_of_the_source_beside_it_is_stale() {
    let in_file = format!("{WITH_ID}{C}    verified: true\n");
    let kb = Kb::new(&["sources[].verified"], &in_file);
    let mut s1 = json!({"id": "s1", "title": "A", "url": URL});
    let c = json!({"title": "C2", "url": "https://example.org/c"});
    set_sources(&kb, json!([s1, c])).unwrap();
    assert!(!kb.file().contains("verified"), "{}", kb.file());
    assert_eq!(kb.records().len(), 1, "{}", kb.ledger());
    s1["verified"] = json!(true);
    set_sources(&kb, json!([s1, c])).unwrap();
    assert!(kb.file().contains("verified: true"), "{}", kb.file());
}

/// The caller edits the source and gives the result of a new check in one patch.
#[test]
fn a_new_value_is_kept_when_the_same_patch_edits_the_source() {
    let kb = Kb::new(&["sources[].verified", "sources[].verified_by"], WITH_ID);
    let old = json!({"verified": true, "verified_by": "old"});
    kb.write_ledger(&[record_of_s1("r-1", None, old)]);
    let s1 =
        json!({"id": "s1", "title": "A2", "url": URL, "verified": false, "verified_by": "old"});
    set_sources(&kb, json!([s1])).unwrap();
    assert!(kb.file().contains("verified: false"), "{}", kb.file());
    assert!(!kb.file().contains("old"), "{}", kb.file());
}
