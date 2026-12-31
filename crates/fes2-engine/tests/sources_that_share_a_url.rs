#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! One page cited twice is two sources with one key. Every reader tells them apart by `value_hash`.

use crate::meta_inline_markers::Kb;
use fes2_model::{
    compute_item_value_hash, EntryProjection, ErrorCode, FesError, GetRequest, MetaAppendRequest,
    MetaKind, MetaListRequest, Outcome, PatchOp, PatchRequest, QueryRequest, Request,
    VerificationStatus,
};
use serde_json::{json, Value};

const URL: &str = "https://example.org/a";
const TWO: &str = "sources:\n  - title: A\n    url: https://example.org/a\n  - title: B\n    url: https://example.org/a\n";

/// The record that says the source called `title` was checked.
fn record(id: &str, author: &str, index: usize, title: &str) -> Value {
    let item = json!({"title": title, "url": URL});
    json!({
        "id": id, "ts": "2026-02-01T09:00:00Z", "author": author, "kind": "verification",
        "target": "field:sources", "note": "", "source_ref": URL, "verdict": "verified",
        "value_hash": compute_item_value_hash("sources", &item).unwrap(),
        "data": {"source_key": "sources", "source_index": index, "verified": true}
    })
}

/// A KB with the two sources and a record of each, as `pyrite kb meta move` leaves it.
fn moved(fields: &str) -> Kb {
    let kb = Kb::new(&["sources[].verified"], fields);
    let author = "pyrite kb meta";
    kb.write_ledger(&[record("r-a", author, 0, "A"), record("r-b", author, 1, "B")]);
    kb
}

fn from_index(kb: &Kb) -> EntryProjection {
    kb.engine()
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap();
    let Outcome::Entry(got) = kb
        .engine()
        .execute(Request::Get(GetRequest {
            id: "n1".into(),
            with_meta_fields: true,
            from_index: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Entry");
    };
    *got
}

fn query_sources(kb: &Kb) -> Value {
    let Outcome::Query(out) = kb
        .engine()
        .execute(Request::Query(QueryRequest {
            with_meta_fields: true,
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Query");
    };
    out.hits[0].meta_fields.as_ref().unwrap()["sources"].clone()
}

/// The ids of the records `fes meta list` calls stale.
fn stale_in_meta_list(kb: &Kb) -> Vec<String> {
    let Outcome::Meta(out) = kb
        .engine()
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "n1".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Meta");
    };
    out.records
        .into_iter()
        .filter(|r| {
            matches!(
                r.verification_status,
                Some(VerificationStatus::Stale { .. })
            )
        })
        .map(|r| r.record.id)
        .collect()
}

/// The value of `verified` for each source, in `meta_fields` and in `kb_meta`.
fn verified(got: &EntryProjection) -> [Vec<Option<bool>>; 2] {
    let of = |sources: Option<&Value>| {
        (0..2)
            .map(|i| sources?.get(i)?.get("verified")?.as_bool())
            .collect()
    };
    [
        of(got.meta_fields.as_ref().unwrap().get("sources")),
        of(got.kb_meta.as_ref().unwrap().fields.get("sources")),
    ]
}

#[test]
fn both_sources_keep_their_values() {
    let kb = moved(TWO);
    for got in [kb.get(), from_index(&kb)] {
        assert_eq!(verified(&got), [[Some(true); 2], [Some(true); 2]]);
        assert!(got.meta_field_stale.is_empty(), "{got:?}");
        assert!(got.meta_field_orphaned.is_empty(), "{got:?}");
        assert!(got.warnings.is_empty(), "{:?}", got.warnings);
    }
    assert_eq!(query_sources(&kb)[1]["verified"], true);
    assert!(stale_in_meta_list(&kb).is_empty());
}

#[test]
fn an_edit_of_one_source_makes_only_its_record_stale() {
    for (from, id, want) in [
        ("title: A", "r-a", [None, Some(true)]),
        ("title: B", "r-b", [Some(true), None]),
    ] {
        let kb = moved(TWO);
        kb.edit(from, "title: C");
        let got = kb.get();
        assert_eq!(verified(&got), [want, want]);
        assert_eq!(got.kb_meta.as_ref().unwrap().stale, [id]);
        let stale: Vec<&str> = got
            .meta_field_stale
            .iter()
            .map(|d| d.record_id.as_str())
            .collect();
        assert_eq!(stale, [id]);
        assert!(got.meta_field_orphaned.is_empty(), "{got:?}");
        assert_eq!(stale_in_meta_list(&kb), [id]);
    }
}

/// `fes meta list` shows the hash the edited source has now, not that of the one beside it.
#[test]
fn a_stale_record_shows_the_current_hash_of_its_own_source() {
    let kb = moved(TWO);
    kb.edit("title: B", "title: C");
    let Outcome::Meta(out) = kb
        .engine()
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "n1".into(),
            kind: None,
            stale_only: true,
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Meta");
    };
    let edited = json!({"title": "C", "url": URL});
    let Some(VerificationStatus::Stale { current_hash, .. }) = &out.records[0].verification_status
    else {
        panic!("expected a stale record: {:?}", out.records);
    };
    assert_eq!(
        current_hash.as_deref(),
        Some(compute_item_value_hash("sources", &edited).unwrap()).as_deref()
    );
}

#[test]
fn equal_sources_are_duplicates_and_get_no_value() {
    let kb = moved(&TWO.replace("title: B", "title: A"));
    kb.write_ledger(&[record("r-a", "pyrite kb meta", 0, "A")]);
    let got = kb.get();
    assert_eq!(verified(&got), [[None; 2], [None; 2]]);
    assert_eq!(got.kb_meta.as_ref().unwrap().duplicates, ["r-a"]);
    assert_eq!(got.meta_field_orphaned.len(), 1);
    let reason = &got.meta_field_orphaned[0].reason;
    assert!(reason.contains("ambiguous duplicate"), "{reason}");
    assert!(got.meta_field_stale.is_empty(), "{got:?}");
}

/// A check a person made, unlike a moved value, counts towards the entry's state.
#[test]
fn a_check_of_the_second_source_does_not_make_the_entry_stale() {
    let kb = Kb::new(&["sources[].verified"], TWO);
    kb.write_ledger(&[record("r-b", "checker", 1, "B")]);
    let state = |kb: &Kb| {
        let e = from_index(kb).epistemic;
        (e.verified_anchors, e.stale_anchors)
    };
    assert_eq!(state(&kb), (1, 0));
    kb.edit("title: A", "title: C");
    assert_eq!(state(&kb), (1, 0));
    kb.edit("title: B", "title: D");
    assert_eq!(state(&kb), (0, 1));
}

#[test]
fn inline_writes_each_value_back_to_its_own_source() {
    let kb = moved(TWO);
    let mut records = kb.records();
    records[1]["data"]["verified"] = json!(false);
    kb.write_ledger(&records);
    kb.inline();
    let file = kb.file();
    let at = |s: &str| {
        file.find(s)
            .unwrap_or_else(|| panic!("'{s}' not in:\n{file}"))
    };
    assert!(at("title: A") < at("verified: true"), "{file}");
    assert!(at("verified: true") < at("title: B"), "{file}");
    assert!(at("title: B") < at("verified: false"), "{file}");
    assert_eq!(kb.inline().meta_records_written, 0);
}

const WITH_ID: &str = "sources:\n  - id: s1\n    title: A\n    url: https://example.org/a\n";

/// A record of the source in [`WITH_ID`]. Pyrite names it only by its URL, `fes` also by its id.
fn record_of_s1(id: &str, item_id: Option<&str>, values: Value) -> Value {
    let mut rec = record(id, "checker", 0, "A");
    let item = json!({"id": "s1", "title": "A", "url": URL});
    rec["value_hash"] = json!(compute_item_value_hash("sources", &item).unwrap());
    rec["data"] = json!({"source_key": "sources", "source_index": 0});
    if let Some(item_id) = item_id {
        rec["data"]["item_id"] = json!(item_id);
    }
    let data = rec["data"].as_object_mut().unwrap();
    data.extend(values.as_object().unwrap().clone());
    rec
}

fn s1(kb: &Kb, sub: &str) -> Value {
    kb.get().meta_fields.unwrap()["sources"][0][sub].clone()
}

#[test]
fn migrate_records_a_value_again_when_a_later_record_names_the_source_by_url() {
    let in_file = format!("{WITH_ID}    verified: true\n");
    let kb = Kb::new(&["sources[].verified"], &in_file);
    kb.migrate();
    let mut records = kb.records();
    records.push(record_of_s1("r-p", None, json!({"verified": false})));
    kb.write_ledger(&records);
    assert_eq!(s1(&kb, "verified"), false);

    kb.write(&in_file);
    assert_eq!(kb.migrate().meta_records_written, 1);
    assert_eq!(s1(&kb, "verified"), true);
    // The new record is now the last one, so the same move again adds nothing.
    kb.write(&in_file);
    assert_eq!(kb.migrate().meta_records_written, 0);
    assert_eq!(s1(&kb, "verified"), true);
}

/// The two sources share a URL, but neither record says anything about the other source.
#[test]
fn migrate_reuses_the_records_of_two_sources_when_one_has_an_id() {
    let in_file = format!("{WITH_ID}    verified: true\n  - title: B\n    url: https://example.org/a\n    verified: false\n");
    let kb = Kb::new(&["sources[].verified"], &in_file);
    assert_eq!(kb.migrate().meta_records_written, 2);
    for _ in 0..2 {
        assert_eq!(verified(&kb.get())[0], [Some(true), Some(false)]);
        kb.write(&in_file);
        assert_eq!(kb.migrate().meta_records_written, 0);
    }
}

#[test]
fn inline_keeps_a_later_value_of_a_source_named_in_another_way() {
    for (first, second) in [(None, Some("s1")), (Some("s1"), None)] {
        let kb = Kb::new(&["sources[].verified"], WITH_ID);
        let old = json!({"verified": true, "verified_by": "old"});
        kb.write_ledger(&[
            record_of_s1("r-1", first, old),
            record_of_s1("r-2", second, json!({"verified_by": "new"})),
        ]);
        kb.inline();
        assert!(kb.file().contains("verified: true"), "{}", kb.file());
        kb.declare(&["sources[].verified", "sources[].verified_by"]);
        assert_eq!(s1(&kb, "verified_by"), "new", "{}", kb.ledger());
    }
}

/// With an `item_id`, `source_ref` may be the evidence for the check, or absent.
#[test]
fn inline_keeps_a_later_value_whose_source_ref_is_not_the_source() {
    for other in [json!("https://evidence.example.org/x"), Value::Null] {
        for by_id_is_later in [true, false] {
            let kb = Kb::new(&["sources[].verified"], WITH_ID);
            let old = json!({"verified": true, "verified_by": "old"});
            let new = json!({"verified_by": "new"});
            let (id_first, id_second) = if by_id_is_later {
                (None, Some("s1"))
            } else {
                (Some("s1"), None)
            };
            let mut records = [
                record_of_s1("r-1", id_first, old),
                record_of_s1("r-2", id_second, new),
            ];
            records[usize::from(by_id_is_later)]["source_ref"] = other.clone();
            kb.write_ledger(&records);
            kb.inline();
            kb.declare(&["sources[].verified", "sources[].verified_by"]);
            assert_eq!(s1(&kb, "verified_by"), "new", "{}", kb.ledger());
        }
    }
}

/// Records a check of one source of `n1`, as `kb_meta_append` does.
fn check(kb: &Kb, kind: MetaKind, index: Option<Value>) -> Result<(), FesError> {
    let mut data = json!({"source_key": "sources", "item_id": URL, "verified": true});
    if let Some(index) = index {
        data["source_index"] = index;
    }
    kb.engine()
        .execute(Request::MetaAppend(MetaAppendRequest {
            id: "n1".into(),
            kind,
            author: "checker".into(),
            target: "field:sources".into(),
            source_ref: Some(URL.into()),
            verdict: (kind == MetaKind::Verification).then(|| "verified".to_owned()),
            data: serde_json::from_value(data).unwrap(),
            kb: None,
            quote: None,
            scope: None,
            resolved: false,
            supersedes: None,
            note: "Checked.".into(),
        }))
        .map(|_| ())
}

#[test]
fn a_new_check_is_recorded_for_the_source_that_source_index_picks() {
    for (index, want) in [(0, [Some(true), None]), (1, [None, Some(true)])] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        check(&kb, MetaKind::Verification, Some(json!(index))).unwrap();
        assert_eq!(verified(&kb.get()), [want, want]);
        assert!(stale_in_meta_list(&kb).is_empty());
    }
}

#[test]
fn a_new_check_that_picks_neither_source_is_refused() {
    let with_other = format!("{TWO}  - title: C\n    url: https://example.org/c\n");
    for kind in [
        MetaKind::Verification,
        MetaKind::Challenge,
        MetaKind::Review,
    ] {
        // The third source has another URL, and there is no tenth.
        for index in [None, Some(json!(2)), Some(json!(9)), Some(json!("1"))] {
            let kb = Kb::new(&["sources[].verified"], &with_other);
            let err = check(&kb, kind, index.clone()).unwrap_err();
            assert_eq!(err.code, ErrorCode::MetaItemUnmatched, "{kind:?} {index:?}");
            let how = err.suggestion().unwrap_or_default();
            assert!(how.contains("data.source_index"), "{how}");
            assert!(kb.records().is_empty(), "{}", kb.ledger());
        }
    }
}

/// Nothing is recorded about the wrong source when the key fits only one, or when all are equal.
#[test]
fn a_new_check_needs_no_index_when_the_hash_is_certain() {
    let one = "sources:\n  - title: A\n    url: https://example.org/a\n";
    for sources in [one.to_owned(), TWO.replace("title: B", "title: A")] {
        for index in [None, Some(json!(7))] {
            let kb = Kb::new(&["sources[].verified"], &sources);
            check(&kb, MetaKind::Verification, index).unwrap();
            assert_eq!(
                kb.records()[0]["value_hash"],
                record("r", "", 0, "A")["value_hash"]
            );
        }
    }
}

/// A source with an `id:` is named by it, so its URL names only the source beside it. An index that
/// points at the source with the `id:` contradicts that.
#[test]
fn a_new_check_is_refused_when_source_index_points_at_a_source_with_an_id() {
    let b = "  - title: B\n    url: https://example.org/a\n";
    for others in [b.to_owned(), b.repeat(2)] {
        let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{others}"));
        let err = check(&kb, MetaKind::Verification, Some(json!(0))).unwrap_err();
        assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
        let how = err.suggestion().unwrap_or_default();
        assert!(how.contains("data.item_id to 's1'"), "{how}");
        assert!(kb.records().is_empty(), "{}", kb.ledger());
        check(&kb, MetaKind::Verification, Some(json!(1))).unwrap();
        assert_eq!(
            kb.records()[0]["value_hash"],
            record("r", "", 1, "B")["value_hash"]
        );
    }
}

fn set_sources(kb: &Kb, value: Value) -> Result<(), FesError> {
    kb.engine()
        .execute(Request::Patch(PatchRequest {
            id: "n1".into(),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value,
            }],
            ..Default::default()
        }))
        .map(|_| ())
}

/// `meta_fields` gives the check of a source with an `id:` that a record names only by its URL. A
/// caller who edits that source and writes the list back must not write the check into the file.
#[test]
fn a_check_read_from_meta_fields_is_not_written_back_onto_an_edited_source() {
    for item_id in [None, Some("s1")] {
        let kb = Kb::new(&["sources[].verified"], WITH_ID);
        kb.write_ledger(&[record_of_s1("r-1", item_id, json!({"verified": true}))]);
        let mut sources = kb.get().meta_fields.unwrap()["sources"].clone();
        assert_eq!(sources[0]["verified"], true);

        let left_out = json!([{"title": "C", "url": "https://example.org/c"}]);
        let err = set_sources(&kb, left_out).unwrap_err();
        assert_eq!(err.code, ErrorCode::MetaItemUnmatched);

        // The first edit makes the record stale. The list the caller holds still has the check.
        for title in ["changed", "again"] {
            sources[0]["title"] = json!(title);
            set_sources(&kb, sources.clone()).unwrap();
            let file = kb.file();
            assert!(file.contains(&format!("title: {title}")), "{file}");
            assert!(!file.contains("verified"), "{file}");
        }
    }
}

/// The record is about the source beside it, so the source with the `id:` can still be left out.
#[test]
fn a_check_of_the_source_beside_it_does_not_protect_a_source_with_an_id() {
    let b = "  - title: B\n    url: https://example.org/a\n";
    let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{b}"));
    kb.write_ledger(&[record("r-b", "checker", 1, "B")]);
    set_sources(&kb, json!([{"title": "B", "url": URL}])).unwrap();
    assert!(!kb.file().contains("s1"), "{}", kb.file());
    let got = kb.get().meta_fields.unwrap();
    assert_eq!(got["sources"][0]["verified"], true);
}

/// No reader gives a value of a superseded record, so it does not protect its source either.
#[test]
fn a_superseded_check_named_by_url_does_not_protect_a_source_with_an_id() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let old = record_of_s1("r-1", None, json!({"verified": true}));
    let mut new = record("r-2", "checker", 0, "C");
    new["source_ref"] = json!("https://example.org/c");
    new["supersedes"] = json!("r-1");
    kb.write_ledger(&[old, new]);
    assert_eq!(s1(&kb, "verified"), Value::Null);
    set_sources(&kb, json!([{"title": "C", "url": "https://example.org/c"}])).unwrap();
    assert!(!kb.file().contains("s1"), "{}", kb.file());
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
    let c = "  - title: C\n    url: https://example.org/c\n";
    let new_url = "https://example.org/new";
    for item_id in [None, Some("s1")] {
        for (key, value) in [("title", "changed"), ("url", new_url)] {
            let start = || {
                let kb = Kb::new(&["sources[].verified"], &format!("{WITH_ID}{c}"));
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
    let c = "  - title: C\n    url: https://example.org/c\n";
    let kb = Kb::new(fields, &format!("{WITH_ID}{c}"));
    let c_item = json!({"title": "C", "url": "https://example.org/c"});
    let mut of_c = record("r-c", "checker", 1, "C");
    of_c["source_ref"] = c_item["url"].clone();
    of_c["value_hash"] = json!(compute_item_value_hash("sources", &c_item).unwrap());
    kb.write_ledger(&[of_c]);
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
