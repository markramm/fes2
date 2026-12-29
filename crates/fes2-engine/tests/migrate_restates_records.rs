#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Moving another sub-key out of a mapping restates the records of the sub-keys moved before it
//! (ADR-0055 3.2, rule 4), so their values are not lost.

use crate::meta_inline_markers::{frontmatter, Kb};
use serde_json::json;

/// Each move changes the mapping's hash, so every record from an earlier move has to follow it.
#[test]
fn each_later_move_restates_the_earlier_records_and_leaves_them_as_history() {
    let kb = Kb::new(
        &["prov.a"],
        "prov:\n  model: m\n  a: 0.9\n  b: note\n  c:\n    d: 3\n",
    );
    let before = frontmatter(&kb.file());
    kb.migrate();
    let first = kb.records().remove(0);
    for declared in [&["prov.a", "prov.b"][..], &["prov.a", "prov.b", "prov.c.d"]] {
        kb.declare(declared);
        kb.migrate();
    }
    assert_eq!(frontmatter(&kb.file())["prov"], json!({"model": "m"}));
    kb.assert_nothing_stale();
    let got = kb.get();
    assert_eq!(json!(got.meta_fields.unwrap()["prov"]), before["prov"]);

    let records = kb.records();
    let old: Vec<&str> = records
        .iter()
        .filter_map(|r| r["supersedes"].as_str())
        .collect();
    assert_eq!(old.len(), 3, "`a` moves on twice and `b` once: {records:?}");
    let history = got.kb_meta.unwrap().history;
    for id in old {
        assert!(history.iter().any(|h| h == id), "{id} not in {history:?}");
    }
    // A copy is not a new check, so it keeps who made the first one and when.
    let copy = records
        .iter()
        .find(|r| r["supersedes"] == first["id"])
        .unwrap();
    for key in ["author", "ts", "data"] {
        assert_eq!(copy[key], first[key], "{key}");
    }

    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
    kb.assert_nothing_stale();
}

/// Releases before the restatement left the first record under the hash it had at its own move.
#[test]
fn inline_restores_a_sub_key_that_an_earlier_release_stranded() {
    let kb = Kb::new(&["prov.a"], "prov:\n  model: m\n  a: 0.9\n  b: note\n");
    let before = frontmatter(&kb.file());
    kb.migrate();
    kb.declare(&["prov.a", "prov.b"]);
    kb.migrate();
    let mut records = kb.records();
    records.retain(|r| r.get("supersedes").is_none());
    assert_eq!(records.len(), 2);
    kb.write_ledger(&records);
    assert_eq!(kb.get().meta_field_stale.len(), 1, "`a` is stranded");

    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
    kb.assert_nothing_stale();
}
