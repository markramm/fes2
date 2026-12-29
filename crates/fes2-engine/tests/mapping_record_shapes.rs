#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A record that gives a sub-key of a mapping has one of two shapes. Pyrite names the mapping in
//! `source_key` and holds each value under its sub-key; older `fes migrate` releases wrote the
//! dotted path and a `value`. Every reader must give the same value for both.

use crate::meta_inline_markers::{frontmatter, Kb};
use fes2_model::{ArtifactVerifyRequest, Outcome, Request};
use serde_json::{json, Value};

const BARE: &str = "prov:\n  model: m\n";

fn record(id: &str, author: &str, mapping: &Value, data: Value) -> Value {
    json!({
        "id": id, "ts": "2026-02-01T09:00:00Z", "author": author, "kind": "comment",
        "target": "field:prov", "note": "Moved declared sub-key prov.a",
        "value_hash": fes2_model::compute_field_value_hash("prov", mapping).unwrap(),
        "data": data
    })
}

fn dotted(sub: &str, value: Value) -> Value {
    json!({"source_key": format!("prov.{sub}"), "subkey": sub, "value": value})
}

fn pyrite(sub: &str, value: Value) -> Value {
    json!({"source_key": "prov", sub: value})
}

fn data_of(kb: &Kb) -> Vec<Value> {
    kb.records().iter().map(|r| r["data"].clone()).collect()
}

#[test]
fn both_shapes_give_the_same_value_through_every_reader() {
    for sub in ["a", "a.b", "value", "subkey"] {
        for shape in [dotted, pyrite] {
            let data = shape(sub, json!(0.9));
            let kb = Kb::new(&[&format!("prov.{sub}")], BARE);
            let pointer = format!("/prov/{}", sub.replace('.', "/"));
            kb.write_ledger(&[record(
                "r-1",
                "checker",
                &json!({"model": "m"}),
                data.clone(),
            )]);

            let got = kb.get();
            let fields = json!(got.meta_fields.unwrap());
            assert_eq!(fields.pointer(&pointer), Some(&json!(0.9)), "{data}");
            let view = got.kb_meta.unwrap();
            let fields = json!(view.fields);
            assert_eq!(fields.pointer(&pointer), Some(&json!(0.9)), "{data}");
            assert!(view.unknown.is_empty(), "{data}: {view:?}");
            assert!(view.history.is_empty(), "{data}: {view:?}");

            assert_eq!(kb.inline().entries_updated, 1, "{data}");
            let file = frontmatter(&kb.file());
            assert_eq!(file.pointer(&pointer), Some(&json!(0.9)), "{data}");
            kb.assert_nothing_stale();
            let (file, ledger) = (kb.file(), kb.ledger());
            assert_eq!(kb.inline().meta_records_written, 0, "{data}");
            assert_eq!((kb.file(), kb.ledger()), (file, ledger), "{data}");
        }
    }
}

#[test]
fn both_shapes_go_stale_and_lose_to_the_file_the_same_way() {
    for shape in [dotted, pyrite] {
        let data = shape("a", json!(0.9));
        let kb = Kb::new(&["prov.a"], BARE);
        kb.write_ledger(&[record(
            "r-1",
            "checker",
            &json!({"model": "old"}),
            data.clone(),
        )]);
        let got = kb.get();
        assert_eq!(got.meta_field_stale.len(), 1, "{data}");
        assert_eq!(got.kb_meta.unwrap().stale, ["r-1"], "{data}");
        assert_eq!(kb.inline().entries_updated, 0, "{data}");

        let mut no_hash = record("r-1", "checker", &json!({}), data.clone());
        no_hash.as_object_mut().unwrap().remove("value_hash");
        kb.write_ledger(&[no_hash]);
        let got = kb.get();
        assert_eq!(
            json!(got.meta_fields.unwrap()["prov"]),
            json!({"model": "m"})
        );
        assert_eq!(got.kb_meta.unwrap().history, ["r-1"], "{data}");

        kb.write("prov:\n  model: m\n  a: ~\n");
        let whole = json!({"model": "m", "a": null});
        kb.write_ledger(&[record("r-1", "checker", &whole, data.clone())]);
        let got = kb.get();
        assert_eq!(got.meta_fields.unwrap()["prov"], whole, "{data}");
        let view = got.kb_meta.unwrap();
        assert_eq!(view.both, ["prov.a"], "{data}");
        assert_eq!(view.history, ["r-1"], "{data}");
    }
}

#[test]
fn a_record_that_gives_several_sub_keys_is_written_back_whole() {
    let kb = Kb::new(&["prov.a", "prov.b"], BARE);
    let data = json!({"source_key": "prov", "a": 1, "b": 2, "c": 3});
    kb.write_ledger(&[record(
        "p-1",
        "pyrite kb meta",
        &json!({"model": "m"}),
        data,
    )]);
    kb.inline();
    let whole = json!({"model": "m", "a": 1, "b": 2});
    assert_eq!(frontmatter(&kb.file())["prov"], whole);
    // `c` is not declared, so only the ledger still holds it.
    let last = kb.records().pop().unwrap();
    assert_eq!(last["supersedes"], "p-1");
    assert_eq!(last["data"], json!({"source_key": "prov", "c": 3}));
    kb.assert_nothing_stale();
}

#[test]
fn migrate_writes_the_pyrite_shape() {
    let kb = Kb::new(
        &["prov.a", "prov.b.c"],
        "prov:\n  model: m\n  a: 0.9\n  b:\n    c: x\n",
    );
    let before = frontmatter(&kb.file());
    kb.migrate();
    assert_eq!(
        data_of(&kb),
        [pyrite("a", json!(0.9)), pyrite("b.c", json!("x"))]
    );
    kb.assert_nothing_stale();
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

/// In the Pyrite shape these values would replace the keys that describe the record.
#[test]
fn migrate_keeps_a_sub_key_named_like_a_key_of_the_record() {
    let hash = format!("sha256:{}", "ab".repeat(32));
    let names = [
        ("source_key", "k"),
        ("restore", "r"),
        ("item_id", "i"),
        ("source_hash", hash.as_str()),
        ("layer_hash", hash.as_str()),
        ("durable_claim", "{worker_id: w}"),
        ("transition", "{from: a, to: b}"),
    ];
    let declared: Vec<String> = names.iter().map(|(n, _)| format!("prov.{n}")).collect();
    let declared: Vec<&str> = declared.iter().map(String::as_str).collect();
    let lines: String = names.iter().map(|(n, v)| format!("  {n}: {v}\n")).collect();
    let kb = Kb::new(&declared, &format!("prov:\n  model: m\n{lines}"));
    let before = frontmatter(&kb.file());
    kb.migrate();
    assert_eq!(frontmatter(&kb.file())["prov"], json!({"model": "m"}));
    for data in data_of(&kb) {
        assert_eq!(data.as_object().unwrap().len(), 3, "{data}");
        assert!(data["subkey"].is_string(), "{data}");
    }
    let Outcome::ArtifactVerify(artifacts) = kb
        .engine()
        .execute(Request::ArtifactVerify(ArtifactVerifyRequest { kb: None }))
        .unwrap()
    else {
        panic!("expected Outcome::ArtifactVerify");
    };
    assert!(artifacts.issues.is_empty(), "{:?}", artifacts.issues);
    let got = kb.get();
    assert_eq!(json!(got.meta_fields.unwrap()["prov"]), before["prov"]);
    let view = got.kb_meta.unwrap();
    assert!(view.unknown.is_empty(), "{view:?}");
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

#[test]
fn migrate_reuses_a_record_in_the_old_shape() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n");
    let bare = json!({"model": "m"});
    let old = record("m-mig-1", "fes-migrate", &bare, dotted("a", json!(0.9)));
    kb.write_ledger(&[old]);
    kb.migrate();
    assert_eq!(data_of(&kb), [dotted("a", json!(0.9))]);
    assert_eq!(kb.get().meta_fields.unwrap()["prov"]["a"], 0.9);
}

/// The Pyrite record comes later, so reusing the first one would give readers 0.5.
#[test]
fn migrate_does_not_reuse_a_record_behind_one_of_the_other_shape() {
    let bare = json!({"model": "m"});
    for first in [dotted, pyrite] {
        for other in ["b", "item_id"] {
            let kb = Kb::new(&["prov.a", "prov.b"], "prov:\n  model: m\n  a: 0.9\n");
            let later = json!({"source_key": "prov", "a": 0.5, other: "x"});
            kb.write_ledger(&[
                record("m-mig-1", "fes-migrate", &bare, first("a", json!(0.9))),
                record("p-1", "pyrite kb meta", &bare, later),
            ]);
            kb.migrate();
            let got = kb.get();
            assert_eq!(got.meta_fields.unwrap()["prov"]["a"], 0.9);
            assert_eq!(got.kb_meta.unwrap().fields["prov"]["a"], 0.9);
        }
    }
}

#[test]
fn migrate_restates_records_of_both_shapes_when_the_mapping_changes() {
    for shape in [dotted, pyrite] {
        let kb = Kb::new(&["prov.a", "prov.b"], "prov:\n  model: m\n  b: 2\n");
        let whole = json!({"model": "m", "b": 2});
        kb.write_ledger(&[record("r-1", "checker", &whole, shape("a", json!(0.9)))]);
        kb.migrate();
        let given = json!({"model": "m", "a": 0.9, "b": 2});
        assert_eq!(json!(kb.get().meta_fields.unwrap()["prov"]), given);
        kb.assert_nothing_stale();
    }
}

/// Readers skip a record whose `source_key` is exactly `v1_snapshot`.
#[test]
fn migrate_keeps_a_sub_key_of_a_mapping_named_v1_snapshot() {
    let kb = Kb::new(&["v1_snapshot.a"], "v1_snapshot:\n  model: m\n  a: 0.9\n");
    let before = frontmatter(&kb.file());
    kb.migrate();
    assert_eq!(kb.get().meta_fields.unwrap()["v1_snapshot"]["a"], 0.9);
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}
