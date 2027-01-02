#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes patch --set` from a list read earlier does not write the check of an edited item.

use crate::meta_inline_markers::Kb;
use crate::sources_that_share_a_url::{record, record_of_s1, set_sources, TWO, URL, WITH_ID};
use fes2_model::{compute_item_value_hash, ErrorCode, PatchOp, PatchRequest, Request};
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

/// A value in the file wins over the ledger, so an older value must not hide the current one. The
/// patch cannot tell an old list from a new check, and leaving the value out would keep the other.
#[test]
fn a_patch_with_only_a_value_that_a_later_record_replaced_is_refused() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let r1 = record_of_s1("r-1", None, json!({"verified": true}));
    let r2 = record_of_s1("r-2", None, json!({"verified": false}));
    kb.write_ledger(std::slice::from_ref(&r1));
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    kb.write_ledger(&[r1, r2]);
    let before = kb.file();
    let err = set_sources(&kb, read).unwrap_err();
    assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
    assert!(err.message.contains("sources[0]"), "{}", err.message);
    assert_eq!(kb.file(), before);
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

/// The caller edits the source and gives the result of a new check in one patch. The new value
/// makes the whole check new, also the part that an earlier check had.
#[test]
fn a_new_value_is_kept_when_the_same_patch_edits_the_source() {
    let kb = Kb::new(&["sources[].verified", "sources[].verified_by"], WITH_ID);
    let old = json!({"verified": true, "verified_by": "old"});
    kb.write_ledger(&[record_of_s1("r-1", None, old)]);
    let s1 =
        json!({"id": "s1", "title": "A2", "url": URL, "verified": false, "verified_by": "old"});
    set_sources(&kb, json!([s1])).unwrap();
    assert!(kb.file().contains("verified: false"), "{}", kb.file());
    assert!(kb.file().contains("verified_by: old"), "{}", kb.file());
}

/// `verified` has two values, so a new check often gives one that an earlier check gave too.
#[test]
fn a_check_changed_back_is_written_whole() {
    for item_id in [None, Some("s1")] {
        let kb = Kb::new(&["sources[].verified", "sources[].verified_by"], WITH_ID);
        let by_ann = json!({"verified": false, "verified_by": "ann"});
        let by_bob = json!({"verified": true, "verified_by": "bob"});
        kb.write_ledger(&[
            record_of_s1("r-1", item_id, by_ann),
            record_of_s1("r-2", item_id, by_bob),
        ]);
        let set = |by: &str| {
            let s1 =
                json!({"id": "s1", "title": "A", "url": URL, "verified": false, "verified_by": by});
            set_sources(&kb, json!([s1]))
        };
        // Each value is known, but Bob's check says otherwise.
        let before = kb.file();
        assert_eq!(set("bob").unwrap_err().code, ErrorCode::MetaItemUnmatched);
        assert_eq!(kb.file(), before);

        set("cat").unwrap();
        let assert_by_cat = || {
            let got = kb.get().meta_fields.unwrap()["sources"][0].clone();
            assert_eq!(got["verified"], false, "{item_id:?}: {got}");
            assert_eq!(got["verified_by"], "cat", "{item_id:?}: {got}");
        };
        assert_by_cat();
        kb.migrate();
        assert!(!kb.file().contains("verified"), "{}", kb.file());
        assert_by_cat();
    }
}

#[test]
fn a_claim_outcome_changed_back_is_written_whole() {
    let fields = &["claims[].outcome", "claims[].verified_by"];
    let kb = Kb::new(fields, "claims:\n  - id: c1\n    text: T\n");
    let set = |outcome: &str, by: &str| {
        let c1 = json!({"id": "c1", "text": "T", "outcome": outcome, "verified_by": by});
        let op = PatchOp::Set {
            field: "claims".into(),
            value: json!([c1]),
        };
        kb.engine()
            .execute(Request::Patch(PatchRequest {
                id: "n1".into(),
                ops: vec![op],
                ..Default::default()
            }))
            .unwrap();
    };
    for (outcome, by) in [("refuted", "ann"), ("confirmed", "bob"), ("refuted", "cat")] {
        set(outcome, by);
        kb.migrate();
        let got = kb.get().meta_fields.unwrap()["claims"][0].clone();
        assert_eq!(got["outcome"], outcome, "{by}: {got}");
        assert_eq!(got["verified_by"], by, "{got}");
    }
}

/// The source was edited in an earlier patch, and then checked again with the same result.
#[test]
fn a_source_checked_again_after_an_edit_keeps_the_whole_check() {
    for (source, item_id) in [
        (json!({"id": "s1", "title": "A", "url": URL}), None),
        (json!({"id": "s1", "title": "A", "url": URL}), Some("s1")),
        (json!({"title": "A", "url": URL}), None),
    ] {
        let yaml = if source.get("id").is_some() {
            WITH_ID
        } else {
            TWO.split("  - title: B").next().unwrap()
        };
        let kb = Kb::new(&["sources[].verified", "sources[].verified_by"], yaml);
        let mut rec = record_of_s1(
            "r-1",
            item_id,
            json!({"verified": true, "verified_by": "ann"}),
        );
        rec["value_hash"] = json!(compute_item_value_hash("sources", &source).unwrap());
        kb.write_ledger(&[rec]);
        let mut edited = kb.get().meta_fields.unwrap()["sources"].clone();
        assert_eq!(edited[0]["verified_by"], "ann");
        edited[0]["title"] = json!("changed");
        assert_no_check_written(&kb, &[edited.clone(), edited.clone()], "copied");
        edited[0]["verified_by"] = json!("bob");
        set_sources(&kb, edited).unwrap();
        let file = kb.file();
        assert!(file.contains("verified: true"), "{file}");
        assert!(file.contains("verified_by: bob"), "{file}");
    }
}

/// A client written in JavaScript sends `1` for the `1.0` it read. That is not a new check.
#[test]
fn a_number_written_in_another_way_is_still_a_copy() {
    let fields = &["sources[].verified", "sources[].confidence"];
    let old = json!({"verified": true, "confidence": 1.0});
    for item_id in [None, Some("s1")] {
        let kb = Kb::new(fields, WITH_ID);
        kb.write_ledger(&[record_of_s1("r-1", item_id, old.clone())]);
        let copy =
            json!([{"id": "s1", "title": "A2", "url": URL, "verified": true, "confidence": 1}]);
        set_sources(&kb, copy.clone()).unwrap();
        set_sources(&kb, copy).unwrap();
        let file = kb.file();
        assert!(!file.contains("verified"), "{item_id:?}: {file}");
        assert!(!file.contains("confidence"), "{item_id:?}: {file}");
    }
    // In force it stays, as any copied value does.
    let kb = Kb::new(fields, WITH_ID);
    kb.write_ledger(&[record_of_s1("r-1", None, old)]);
    let same = json!([{"id": "s1", "title": "A", "url": URL, "verified": true, "confidence": 1}]);
    set_sources(&kb, same).unwrap();
    assert!(kb.file().contains("confidence: 1"), "{}", kb.file());
}

/// Where a page is archived says nothing about who checked it.
#[test]
fn a_new_archive_url_does_not_make_a_copied_check_new() {
    let fields = &["sources[].verified", "sources[].archive_url"];
    let kb = Kb::new(fields, WITH_ID);
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true}))]);
    let mut list = kb.get().meta_fields.unwrap()["sources"].clone();
    list[0]["title"] = json!("changed");
    set_sources(&kb, list.clone()).unwrap();
    list[0]["archive_url"] = json!("https://archive.example/a");
    set_sources(&kb, list.clone()).unwrap();
    let file = kb.file();
    assert!(file.contains("archive_url"), "{file}");
    assert!(!file.contains("verified"), "{file}");
    // Nor does another one than the file has contradict a check.
    list[0]["archive_url"] = json!("https://archive.example/b");
    set_sources(&kb, list).unwrap();
    let file = kb.file();
    assert!(file.contains("https://archive.example/b"), "{file}");
    assert!(!file.contains("verified"), "{file}");
}

/// Going back to content that was checked before puts that older check in force again. The list is
/// not old, so the edit is made. Sent once more it looks like a new check, and is refused.
#[test]
fn an_edit_that_goes_back_to_checked_content_is_not_refused() {
    let fields = &["sources[].verified", "sources[].verified_by"];
    let changed = json!({"id": "s1", "title": "B", "url": URL});
    for item_id in [None, Some("s1")] {
        let of_a = |id: &str, value: Value| record_of_s1(id, item_id, value);
        let of_b = |id: &str, value: Value| {
            let mut rec = record_of_s1(id, item_id, value);
            rec["value_hash"] = json!(compute_item_value_hash("sources", &changed).unwrap());
            rec
        };
        let no = json!({"verified": false, "verified_by": "ann"});
        let yes = json!({"verified": true, "verified_by": "bob"});
        for ledger in [
            [of_a("r-1", no.clone()), of_b("r-2", yes.clone())],
            [of_b("r-1", yes), of_a("r-2", no)],
        ] {
            let kb = Kb::new(fields, &WITH_ID.replace("title: A", "title: B"));
            kb.write_ledger(&ledger);
            let mut list = kb.get().meta_fields.unwrap()["sources"].clone();
            assert_eq!(list[0]["verified"], true);
            list[0]["title"] = json!("A");
            assert_no_check_written(&kb, std::slice::from_ref(&list), "back");
            let before = kb.file();
            let err = set_sources(&kb, list).unwrap_err();
            assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
            assert_eq!(kb.file(), before);
            let got = kb.get().meta_fields.unwrap()["sources"][0].clone();
            assert_eq!(got["verified_by"], "ann", "{got}");
        }
    }
}

/// `meta_fields` takes no value from a record without `source_key`, so none may be in the way.
#[test]
fn a_list_just_read_is_not_refused_for_a_record_that_no_reader_uses() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let mut other = record_of_s1("r-2", Some("s1"), json!({"verified": false}));
    other["data"].as_object_mut().unwrap().remove("source_key");
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true})), other]);
    let read = kb.get().meta_fields.unwrap()["sources"].clone();
    assert_eq!(read[0]["verified"], true);
    set_sources(&kb, read).unwrap();
    assert!(kb.file().contains("verified: true"), "{}", kb.file());
}

/// The source went back to content that Bob checked. Ann then checks it, with the result she had
/// for the content in between. Her record is the later one, but Bob's is in force.
#[test]
fn a_check_of_restored_content_is_never_dropped_while_another_is_in_force() {
    let fields = &["sources[].verified", "sources[].verified_by"];
    let changed = json!({"id": "s1", "title": "B", "url": URL});
    for item_id in [None, Some("s1")] {
        let of_a = json!({"verified": true, "verified_by": "bob"});
        let of_b = json!({"verified": false, "verified_by": "ann"});
        let mut rec_b = record_of_s1("r-2", item_id, of_b);
        rec_b["value_hash"] = json!(compute_item_value_hash("sources", &changed).unwrap());
        // The second time the file already has a value of its own for one of the keys.
        for in_file in ["", "    verified: true\n"] {
            let kb = Kb::new(fields, &format!("{WITH_ID}{in_file}"));
            kb.write_ledger(&[record_of_s1("r-1", item_id, of_a.clone()), rec_b.clone()]);
            let before = kb.file();
            let s1 = json!({"id": "s1", "title": "A", "url": URL, "verified": false, "verified_by": "ann"});
            let err = set_sources(&kb, json!([s1])).unwrap_err();
            assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
            assert_eq!(kb.file(), before);
        }
    }
}

/// `s1` was never edited. The later record with the same value is about the source beside it.
#[test]
fn a_check_is_not_dropped_because_of_a_later_record_of_another_source() {
    let s2 = "  - id: s2\n    title: changed\n    url: https://example.org/a\n";
    let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{s2}"));
    let mut of_s2 = record("r-2", "checker", 1, "B");
    of_s2["data"]["verified"] = json!(false);
    of_s2["data"]
        .as_object_mut()
        .unwrap()
        .remove("source_index");
    kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true})), of_s2]);
    let before = kb.file();
    let mut list = kb.get().meta_fields.unwrap()["sources"].clone();
    assert_eq!(list[0]["verified"], true);
    list[0]["verified"] = json!(false);
    let err = set_sources(&kb, list).unwrap_err();
    assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
    assert_eq!(kb.file(), before);
}

/// No reader shows the value of a record without `source_key`, so nobody can have copied it.
#[test]
fn a_first_check_is_kept_beside_a_record_that_no_reader_uses() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let mut rec = record_of_s1("r-1", Some("s1"), json!({"verified": true}));
    rec["data"].as_object_mut().unwrap().remove("source_key");
    kb.write_ledger(&[rec]);
    let s1 = json!({"id": "s1", "title": "A", "url": URL, "verified": true});
    set_sources(&kb, json!([s1])).unwrap();
    assert!(kb.file().contains("verified: true"), "{}", kb.file());
}

/// Only the file says otherwise. Writing one half of the check and dropping the other would lose
/// who made it.
#[test]
fn a_known_check_is_not_split_when_the_file_has_another_value() {
    let fields = &["sources[].verified", "sources[].verified_by"];
    let changed = json!({"id": "s1", "title": "B", "url": URL});
    for item_id in [None, Some("s1")] {
        let kb = Kb::new(fields, &format!("{WITH_ID}    verified: true\n"));
        let by_ann = json!({"verified": false, "verified_by": "ann"});
        let mut rec = record_of_s1("r-1", item_id, by_ann);
        rec["value_hash"] = json!(compute_item_value_hash("sources", &changed).unwrap());
        kb.write_ledger(&[rec]);
        let before = kb.file();
        let s1 =
            json!({"id": "s1", "title": "A", "url": URL, "verified": false, "verified_by": "ann"});
        let err = set_sources(&kb, json!([s1])).unwrap_err();
        assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
        assert_eq!(kb.file(), before);
    }
}

/// The record holds the hash of the time in UTC, and the list that the caller read has the time as
/// written. An item the patch does not edit keeps its check, also when two sources share a URL.
#[test]
fn a_check_beside_a_timestamp_with_an_offset_is_in_force_for_an_unedited_item() {
    let at = "2026-01-01T10:00:00+02:00";
    let source = |id: &str, title: &str, by: &str| {
        format!("  - id: {id}\n    title: {title}\n    url: {URL}\n    at: {at}\n    verified: true\n    verified_by: {by}\n")
    };
    let fields = format!(
        "sources:\n{}{}",
        source("s1", "A", "ann"),
        source("s2", "B", "bob")
    );
    let start = || {
        let kb = Kb::new(&["sources[].verified", "sources[].verified_by"], &fields);
        kb.migrate();
        assert!(!kb.file().contains("verified"), "{}", kb.file());
        let read = kb.get().meta_fields.unwrap()["sources"].clone();
        (kb, read)
    };
    let checks = |kb: &Kb| {
        let list = kb.get().meta_fields.unwrap()["sources"].clone();
        let list = list.as_array().unwrap().clone();
        list.into_iter()
            .map(|s| (s["title"].clone(), s.get("verified_by").cloned()))
            .collect::<Vec<_>>()
    };
    let (ann, bob) = (Some(json!("ann")), Some(json!("bob")));

    let (kb, mut list) = start();
    let new = json!({"id": "s3", "title": "C", "url": URL});
    list.as_array_mut().unwrap().insert(0, new);
    set_sources(&kb, list).unwrap();
    let want = [
        (json!("C"), None),
        (json!("A"), ann),
        (json!("B"), bob.clone()),
    ];
    assert_eq!(checks(&kb), want);

    // The check of an edited source is still left out, on a second patch from the same list too.
    let (kb, list) = start();
    for _ in 0..2 {
        set_sources(&kb, with(&list, 0, "title", "changed")).unwrap();
        assert_eq!(
            checks(&kb),
            [(json!("changed"), None), (json!("B"), bob.clone())]
        );
    }
    // The first patch put the time in quotes. Going back to the checked content keeps the check.
    for _ in 0..2 {
        set_sources(&kb, list.clone()).unwrap();
    }
    assert_eq!(checks(&kb)[0], (json!("A"), Some(json!("ann"))));

    // The same after a patch from a list that was read without the checks.
    let (kb, list) = start();
    let mut bare = list.clone();
    for item in bare.as_array_mut().unwrap() {
        item.as_object_mut()
            .unwrap()
            .retain(|k, _| !k.starts_with("verified"));
    }
    set_sources(&kb, bare).unwrap();
    set_sources(&kb, list).unwrap();
    let want = [(json!("A"), Some(json!("ann"))), (json!("B"), bob)];
    assert_eq!(checks(&kb), want);
}

/// Once the time is in quotes, the record with the hash of the time as written is the one in force.
/// A later record with the hash in UTC neither refuses a list just read nor replaces that check.
#[test]
fn a_check_from_before_the_time_was_quoted_does_not_outrank_the_one_in_force() {
    let item = |at: &str| json!({"id": "s1", "title": "A", "url": URL, "at": at});
    let (at, utc) = ("2026-01-01T10:00:00+02:00", "2026-01-01T08:00:00Z");
    let of = |id: &str, at: &str, verified: bool, by: &str| {
        let data = json!({"verified": verified, "verified_by": by});
        let mut rec = record_of_s1(id, None, data);
        rec["value_hash"] = json!(compute_item_value_hash("sources", &item(at)).unwrap());
        rec
    };
    let checked = |verified: bool, by: &str| {
        let mut item = item(at);
        item["verified"] = json!(verified);
        item["verified_by"] = json!(by);
        item
    };
    let declared = &["sources[].verified", "sources[].verified_by"];
    let kb = Kb::new(declared, &format!("{WITH_ID}    at: \"{at}\"\n"));
    kb.write_ledger(&[of("r-1", at, false, "bob"), of("r-2", utc, true, "ann")]);
    let before = kb.file();
    let err = set_sources(&kb, json!([checked(true, "ann")])).unwrap_err();
    assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
    assert_eq!(kb.file(), before);
    let mut list = kb.get().meta_fields.unwrap()["sources"].clone();
    assert_eq!(list[0]["verified_by"], "bob");
    let new = json!({"id": "s3", "title": "C", "url": URL});
    list.as_array_mut().unwrap().push(new);
    set_sources(&kb, list).unwrap();
    assert_eq!(
        kb.get().meta_fields.unwrap()["sources"][0]["verified_by"],
        "bob"
    );

    // No view shows a check here. An older one is left out, and the newest is written.
    for (by, written) in [("ann", false), ("bob", true)] {
        let kb = Kb::new(declared, &format!("{WITH_ID}    at: \"{at}\"\n"));
        kb.write_ledger(&[of("r-1", utc, true, "ann"), of("r-2", utc, false, "bob")]);
        set_sources(&kb, json!([checked(by == "ann", by)])).unwrap();
        assert_eq!(kb.file().contains("verified_by"), written, "{}", kb.file());
    }
}
