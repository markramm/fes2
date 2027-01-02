#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `fes patch --set` keeps the checks of items that hold a plain timestamp with an offset. It puts
//! the time in quotes, and then a record with the hash of the time in UTC matches no item.

use crate::meta_inline_markers::Kb;
use crate::sources_that_share_a_url::{record_of_s1, set_sources, URL, WITH_ID};
use fes2_model::{compute_item_value_hash, ErrorCode};
use serde_json::json;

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
    let mut edited = list.clone();
    edited[0]["title"] = json!("changed");
    for _ in 0..2 {
        set_sources(&kb, edited.clone()).unwrap();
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

    // No view shows a check here. The newest is written whole, and no part of an older one is.
    let quoted = format!("{WITH_ID}    at: \"{at}\"\n");
    let older_and_newer = |by: &str| [of("r-1", utc, true, by), of("r-2", utc, false, "bob")];
    for (older, given, written) in [
        ("ann", checked(true, "ann"), false),
        ("bob", checked(true, "bob"), false),
        ("ann", checked(false, "bob"), true),
    ] {
        let kb = Kb::new(declared, &quoted);
        kb.write_ledger(&older_and_newer(older));
        set_sources(&kb, json!([given])).unwrap();
        assert_eq!(kb.file().contains("verified"), written, "{}", kb.file());
    }

    // A newer value that someone wrote in the file is not replaced.
    let kb = Kb::new(declared, &format!("{quoted}    verified: false\n"));
    kb.write_ledger(&[of("r-1", utc, true, "ann")]);
    let err = set_sources(&kb, json!([checked(true, "ann")])).unwrap_err();
    assert_eq!(err.code, ErrorCode::MetaItemUnmatched);
}
