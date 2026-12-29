#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `kb_meta` calls a record current or stale by the same hash `fes meta verify` wrote, and
//! `fes meta list` checks.

use crate::meta_inline_markers::Kb;
use fes2_model::{
    parse_yaml_to_jcs_json, GetRequest, KbMetaView, MetaAppendRequest, MetaKind, MetaListRequest,
    Outcome, Request, VerificationStatus,
};
use serde_json::{json, Value};

const AT: &str = "2026-01-01T10:00:00+02:00";

/// Writes a verification of `target`, as `fes meta verify` does, and returns its id.
fn verify(kb: &Kb, target: &str) -> String {
    let Outcome::Meta(out) = kb
        .engine()
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "n1".into(),
            author: "checker".into(),
            kind: MetaKind::Verification,
            target: target.into(),
            quote: None,
            source_ref: Some("https://example.org/source".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: std::collections::BTreeMap::new(),
            note: "Checked".into(),
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Meta");
    };
    out.records[0].record.id.clone()
}

fn view(kb: &Kb, req: GetRequest) -> KbMetaView {
    let Outcome::Entry(got) = kb
        .engine()
        .execute(Request::Get(GetRequest {
            id: "n1".into(),
            with_meta_fields: true,
            ..req
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Entry");
    };
    got.kb_meta.unwrap()
}

/// `kb_meta` as each kind of read gives it. The index is brought up to date first.
fn views(kb: &Kb) -> [KbMetaView; 3] {
    kb.engine()
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap();
    [
        view(kb, GetRequest::default()),
        view(
            kb,
            GetRequest {
                max_body_lines: Some(1),
                ..Default::default()
            },
        ),
        view(
            kb,
            GetRequest {
                from_index: true,
                ..Default::default()
            },
        ),
    ]
}

fn fresh_in_meta_list(kb: &Kb) -> bool {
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
    out.records[0].verification_status == Some(VerificationStatus::Fresh)
}

/// Verifies `target` in a file with `fields`, then changes `from` to `to`.
fn assert_current_until_changed(fields: &str, target: &str, (from, to): (&str, &str)) {
    let kb = Kb::new(&["prov.a"], fields);
    kb.edit("Body.\n", "Body.\n\nSecond.\n");
    let id = verify(&kb, target);
    assert!(fresh_in_meta_list(&kb), "{target} in:\n{fields}");
    for got in views(&kb) {
        assert_eq!(got.current, [id.as_str()], "{target} in:\n{fields}{got:?}");
        assert!(got.stale.is_empty(), "{got:?}");
    }
    kb.edit(from, to);
    assert!(!fresh_in_meta_list(&kb), "{target} in:\n{fields}");
    for got in views(&kb) {
        assert_eq!(got.stale, [id.as_str()], "{target} in:\n{fields}{got:?}");
        assert!(got.current.is_empty(), "{got:?}");
    }
}

#[test]
fn a_verified_dotted_target_is_current_until_its_value_changes() {
    let fields = "prov:\n  model: m1\n  deep:\n    er: x1\n";
    assert_current_until_changed(fields, "field:prov.model", ("m1", "m2"));
    assert_current_until_changed(fields, "field:prov.deep.er", ("x1", "x2"));
    assert_current_until_changed(fields, "field:prov.model", ("  model: m1\n", ""));
    // A key with the dotted name itself comes first.
    let literal = "prov.model: m1\nprov:\n  model: other\n";
    assert_current_until_changed(literal, "field:prov.model", ("m1", "m2"));
}

#[test]
fn a_verified_timestamp_with_an_offset_is_current_until_it_changes() {
    let later = (AT, "2026-01-01T11:00:00+02:00");
    let mapping = format!("prov:\n  model: m\n  at: {AT}\n");
    let list = format!("items:\n  - id: i1\n    at: {AT}\n");
    for target in ["field:prov", "field:prov.at"] {
        assert_current_until_changed(&mapping, target, later);
    }
    assert_current_until_changed(&list, "field:items", later);
    // The hash of a whole entry covers `date`, but no field that may be moved to the ledger.
    for target in ["field:date", "entry"] {
        assert_current_until_changed(&format!("date: {AT}\n"), target, later);
    }
}

/// Only a plain scalar is a timestamp. A quoted one is a string, and is hashed as written.
#[test]
fn a_quoted_timestamp_is_not_the_same_value_as_a_plain_one() {
    let fields = format!("prov:\n  at: \"{AT}\"\n");
    assert_current_until_changed(&fields, "field:prov", (&format!("\"{AT}\""), AT));
}

/// A time without an offset has no hash, but it must not take the others with it.
#[test]
fn an_unhashable_field_leaves_the_others_current() {
    let fields = format!("local: 2026-01-01T10:00:00\nprov:\n  at: {AT}\n");
    let later = (AT, "2026-01-01T11:00:00+02:00");
    assert_current_until_changed(&fields, "field:prov", later);
}

fn split_record(field: &str, hash: String, data: Value) -> Value {
    json!({
        "id": "r-1", "ts": "2026-02-01T09:00:00Z", "author": "checker", "kind": "comment",
        "target": format!("field:{field}"), "note": "", "value_hash": hash, "data": data
    })
}

/// Pyrite and `fes migrate` hash a plain timestamp in UTC. `kb_meta` used to accept only the hash of
/// the time as written, and a record that holds that one must not turn stale.
#[test]
fn records_of_sub_keys_attach_under_either_hash_of_a_timestamp() {
    let mapping = format!("prov:\n  at: {AT}\n");
    let list = format!("claims:\n  - id: c1\n    assertion: x\n    at: {AT}\n");
    let utc = parse_yaml_to_jcs_json(&format!("{mapping}{list}")).unwrap();
    let written = json!({
        "prov": {"at": AT}, "claims": [{"id": "c1", "assertion": "x", "at": AT}]
    });
    assert_ne!(utc, written);
    for value in [utc, written] {
        let kb = Kb::new(&["prov.a", "claims[].outcome"], &mapping);
        let hash = fes2_model::compute_field_value_hash("prov", &value["prov"]).unwrap();
        let data = json!({"source_key": "prov", "a": 0.9});
        kb.write_ledger(&[split_record("prov", hash, data)]);
        for got in views(&kb) {
            assert_eq!(json!(got.fields), json!({"prov": {"a": 0.9}}), "{got:?}");
        }
        kb.edit(AT, "2026-01-01T11:00:00+02:00");
        for got in views(&kb) {
            assert_eq!(got.stale, ["r-1"], "{got:?}");
        }

        kb.write(&list);
        let hash = fes2_model::compute_item_value_hash("claims", &value["claims"][0]).unwrap();
        let data = json!({"source_key": "claims", "item_id": "c1", "outcome": "verified"});
        kb.write_ledger(&[split_record("claims", hash, data)]);
        for got in views(&kb) {
            let want = json!({"claims": [{"outcome": "verified"}]});
            assert_eq!(json!(got.fields), want, "{got:?}");
        }
        kb.edit(AT, "2026-01-01T11:00:00+02:00");
        for got in views(&kb) {
            assert_eq!(got.stale, ["r-1"], "{got:?}");
        }
    }
}
