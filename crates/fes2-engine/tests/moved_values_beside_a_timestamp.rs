#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A value moved out from beside a plain timestamp with an offset is read and restored. Its record
//! holds the hash of the time in UTC, and the parsed frontmatter holds the time as written.

use crate::meta_inline_markers::{frontmatter, Kb};
use fes2_model::{
    compute_field_value_hash, compute_item_value_hash, parse_yaml_to_jcs_json, ClaimItem,
    ClaimsRequest, EntryProjection, GetRequest, Outcome, QueryRequest, Request,
};
use serde_json::{json, Value};

const AT: &str = "2026-01-01T10:00:00+02:00";
const LATER: &str = "2026-01-01T11:00:00+02:00";

fn claim(id: &str, moved: &str) -> String {
    format!("  - id: {id}\n    assertion: x\n    at: {AT}\n{moved}")
}

fn claims(kb: &Kb) -> Vec<ClaimItem> {
    let Outcome::Claims(out) = kb
        .engine()
        .execute(Request::Claims(ClaimsRequest {
            id: "n1".into(),
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Claims");
    };
    out.claims
}

fn get_from_index(kb: &Kb) -> EntryProjection {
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

fn queried_meta_fields(kb: &Kb) -> Value {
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
    json!(out.hits[0].meta_fields)
}

/// Asserts that every read of the entry gives `value` at `path`, or that all call `id` stale.
fn assert_reads_agree(kb: &Kb, path: &str, value: Option<&str>, id: &str) {
    for got in [kb.get(), get_from_index(kb)] {
        let view = got.kb_meta.unwrap();
        let fields = [json!(got.meta_fields), json!(view.fields)];
        for fields in fields {
            let found = fields.pointer(path).and_then(Value::as_str);
            assert_eq!(found, value, "{path} in {fields}");
        }
        let stale: Vec<&str> = got
            .meta_field_stale
            .iter()
            .map(|s| s.record_id.as_str())
            .collect();
        let want: &[&str] = if value.is_some() { &[] } else { &[id] };
        assert_eq!(stale, want);
        assert_eq!(view.stale, want);
    }
    let queried = queried_meta_fields(kb);
    let found = queried.pointer(path).and_then(Value::as_str);
    assert_eq!(found, value, "{path} in {queried}");
}

fn record(id: &str, field: &str, hash: String, data: Value) -> Value {
    json!({
        "id": id, "ts": "2026-02-01T09:00:00Z", "author": "pyrite", "kind": "comment",
        "target": format!("field:{field}"), "note": "", "value_hash": hash, "data": data
    })
}

/// The hash of the mapping `prov` in `fields`, with plain times in UTC.
fn utc_mapping_hash(fields: &str) -> String {
    let value = parse_yaml_to_jcs_json(fields).unwrap();
    compute_field_value_hash("prov", &value["prov"]).unwrap()
}

#[test]
fn inline_restores_what_migrate_moved_out_of_a_list_item() {
    for (declared, fields) in [
        (
            "claims[].outcome",
            format!("claims:\n{}", claim("c1", "    outcome: verified\n")),
        ),
        (
            "sources[].verified_by",
            format!(
                "sources:\n  - url: https://example.org/1\n    at: {AT}\n    verified_by: ed\n"
            ),
        ),
        (
            "claims[].outcome",
            format!("claims: [{{id: c1, at: {AT}, outcome: verified}}]\n"),
        ),
    ] {
        let kb = Kb::new(&[declared], &fields);
        let before = frontmatter(&kb.file());
        kb.migrate();
        assert_ne!(frontmatter(&kb.file()), before, "nothing moved");
        let out = kb.inline();
        assert!(out.stale_records.is_empty(), "{out:?}");
        assert_eq!(frontmatter(&kb.file()), before);
        kb.assert_nothing_stale();
        let (file, ledger) = (kb.file(), kb.ledger());
        kb.inline();
        assert_eq!((kb.file(), kb.ledger()), (file, ledger), "a second inline");
    }
}

#[test]
fn every_view_gives_the_value_of_a_list_item_until_the_time_changes() {
    let fields = format!("claims:\n{}", claim("c1", "    outcome: verified\n"));
    let kb = Kb::new(&["claims[].outcome"], &fields);
    kb.migrate();
    let id = kb.records()[0]["id"].as_str().unwrap().to_owned();

    assert_reads_agree(&kb, "/claims/0/outcome", Some("verified"), &id);
    let got = claims(&kb).remove(0).verification;
    assert_eq!(got.outcome.as_deref(), Some("verified"));
    assert!(!got.stale, "{got:?}");

    kb.edit(AT, LATER);
    assert_reads_agree(&kb, "/claims/0/outcome", None, &id);
    assert!(claims(&kb)[0].verification.stale);
    let out = kb.inline();
    assert_eq!(out.stale_records.len(), 1, "{out:?}");
    assert!(!kb.file().contains("outcome"), "{}", kb.file());

    // Once the value is back, `fes claims` still names the record it came from.
    kb.edit(LATER, AT);
    kb.inline();
    let got = claims(&kb).remove(0).verification;
    assert_eq!(got.outcome.as_deref(), Some("verified"));
    assert!(!got.stale, "{got:?}");
    assert_eq!(got.record_id, Some(id));
}

#[test]
fn every_view_gives_the_value_of_a_mapping_until_the_time_changes() {
    let fields = format!("prov:\n  at: {AT}\n");
    let kb = Kb::new(&["prov.a"], &fields);
    let data = json!({"source_key": "prov", "a": "one"});
    kb.write_ledger(&[record("r-1", "prov", utc_mapping_hash(&fields), data)]);
    assert_reads_agree(&kb, "/prov/a", Some("one"), "r-1");

    kb.edit(AT, LATER);
    assert_reads_agree(&kb, "/prov/a", None, "r-1");
    assert_eq!(kb.inline().stale_records.len(), 1);

    kb.edit(LATER, AT);
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert_eq!(
        frontmatter(&kb.file())["prov"],
        json!({"at": AT, "a": "one"})
    );
    kb.assert_nothing_stale();
}

/// Inline writes the whole list or mapping again. What it did not write back must stay in force.
#[test]
fn inline_keeps_the_other_records_beside_the_time_in_force() {
    let fields = format!(
        "claims:\n{}{}",
        claim("c1", "    outcome: verified\n    read: fetched\n"),
        claim("c2", "    read: cached\n")
    );
    let kb = Kb::new(&["claims[].outcome", "claims[].read"], &fields);
    let before = frontmatter(&kb.file());
    kb.migrate();
    kb.declare(&["claims[].outcome"]);
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert!(!kb.file().contains("read: "), "{}", kb.file());

    kb.declare(&["claims[].outcome", "claims[].read"]);
    kb.assert_nothing_stale();
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);

    let fields = format!("prov:\n  at: {AT}\n");
    let kb = Kb::new(&["prov.a"], &fields);
    let data = json!({"source_key": "prov", "a": "one", "b": "two"});
    kb.write_ledger(&[record("r-1", "prov", utc_mapping_hash(&fields), data)]);
    kb.inline();
    kb.declare(&["prov.a", "prov.b"]);
    kb.assert_nothing_stale();
    kb.inline();
    let want = json!({"at": AT, "a": "one", "b": "two"});
    assert_eq!(frontmatter(&kb.file())["prov"], want);
}

#[test]
fn inline_marks_a_value_already_back_beside_the_time() {
    let fields = format!("prov:\n  at: {AT}\n");
    let kb = Kb::new(&["prov.a"], &fields);
    let data = json!({"source_key": "prov", "a": "one", "b": "two"});
    kb.write_ledger(&[record("r-1", "prov", utc_mapping_hash(&fields), data)]);
    let with_value = format!("{fields}  a: one\n");
    kb.write(&with_value);
    let file = kb.file();
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert_eq!(kb.file(), file);
    // The time is still plain, so the restated record holds the hash Pyrite takes.
    let restated = kb.records().pop().unwrap();
    assert_eq!(restated["supersedes"], "r-1");
    assert_eq!(restated["value_hash"], utc_mapping_hash(&with_value));
}

/// A later record gives the value, whichever of the two hashes each one holds.
#[test]
fn the_later_record_wins_under_either_hash() {
    let fields = format!("claims:\n{}", claim("c1", ""));
    let utc = parse_yaml_to_jcs_json(&fields).unwrap()["claims"][0].clone();
    let written = json!({"id": "c1", "assertion": "x", "at": AT});
    for (first, second) in [(&utc, &written), (&written, &utc)] {
        let kb = Kb::new(&["claims[].outcome"], &fields);
        let rec = |id: &str, item: &Value, outcome: &str, read: &str| {
            let hash = compute_item_value_hash("claims", item).unwrap();
            let data =
                json!({"source_key": "claims", "item_id": "c1", "outcome": outcome, "read": read});
            record(id, "claims", hash, data)
        };
        kb.write_ledger(&[
            rec("r-1", first, "disputed", "cached"),
            rec("r-2", second, "verified", "fetched"),
        ]);
        kb.inline();
        assert_eq!(frontmatter(&kb.file())["claims"][0]["outcome"], "verified");
        kb.declare(&["claims[].outcome", "claims[].read"]);
        kb.assert_nothing_stale();
        kb.inline();
        assert_eq!(frontmatter(&kb.file())["claims"][0]["read"], "fetched");
    }
}

#[test]
fn moving_a_second_sub_key_keeps_a_record_beside_the_time_in_force() {
    let bare = format!("prov:\n  at: {AT}\n  b: two\n");
    let kb = Kb::new(&["prov.a", "prov.b"], &bare);
    let data = json!({"source_key": "prov", "a": "one"});
    kb.write_ledger(&[record("r-1", "prov", utc_mapping_hash(&bare), data)]);
    kb.migrate();
    assert!(!kb.file().contains("b: two"), "{}", kb.file());
    kb.assert_nothing_stale();
    kb.inline();
    let got = frontmatter(&kb.file());
    assert_eq!(got["prov"]["a"], "one");
    assert_eq!(got["prov"]["b"], "two");
}

/// Writing `c1` back rewrites `c2` too, which nobody changed. What was said about `c2` still holds.
#[test]
fn inline_changes_nothing_about_an_item_it_only_rewrites() {
    let fields = format!("claims:\n{}{}", claim("c1", ""), claim("c2", ""));
    let utc = parse_yaml_to_jcs_json(&fields).unwrap();
    let as_written = json!({"id": "c2", "assertion": "x", "at": AT});
    let rec = |id: &str, item: &Value, verdict: &str, data: Value| {
        let hash = compute_item_value_hash("claims", item).unwrap();
        let mut rec = record(id, "claims", hash, data);
        rec["data"]["source_key"] = json!("claims");
        rec["data"]["item_id"] = item["id"].clone();
        if !verdict.is_empty() {
            rec["kind"] = json!("verification");
            rec["verdict"] = json!(verdict);
            rec["source_ref"] = json!("https://example.org/source");
        }
        rec
    };
    let (c1, c2) = (&utc["claims"][0], &utc["claims"][1]);
    let older = rec("r-2", c2, "wrong", json!({"read": "cached"}));
    let challenge = {
        let mut open = rec("r-3", c2, "", json!({}));
        open["kind"] = json!("challenge");
        open
    };
    for about_c2 in [
        vec![older.clone(), rec("r-3", c2, "verified", json!({}))],
        vec![
            older.clone(),
            rec("r-3", &as_written, "verified", json!({})),
        ],
        vec![rec("r-2", c2, "verified", json!({}))],
        vec![
            older.clone(),
            rec("r-3", &as_written, "", json!({"read": null})),
        ],
        vec![older, challenge],
    ] {
        let kb = Kb::new(&["claims[].outcome"], &fields);
        let mut ledger = vec![rec("r-1", c1, "", json!({"outcome": "verified"}))];
        ledger.extend(about_c2);
        kb.write_ledger(&ledger);
        let state = || {
            kb.declare(&["claims[].outcome", "claims[].read"]);
            let (mut claim, got) = (claims(&kb).remove(1).verification, kb.get());
            claim.record_id = None;
            let fields = json!(got.kb_meta.unwrap().fields);
            let read = fields.pointer("/claims/1/read").cloned();
            kb.declare(&["claims[].outcome"]);
            (claim, read, got.epistemic.open_challenges)
        };
        let before = state();
        kb.inline();
        assert!(kb.file().contains("outcome: verified"), "{}", kb.file());
        assert_eq!(state(), before, "{}", kb.ledger());
        let after = (kb.file(), kb.ledger());
        kb.inline();
        assert_eq!((kb.file(), kb.ledger()), after, "a second inline");
    }
}

#[test]
fn a_record_the_file_overrides_stays_history_when_its_item_is_rewritten() {
    let fields = format!(
        "claims:\n{}{}",
        claim("c1", "    outcome: verified\n"),
        claim("c2", "    outcome: verified\n")
    );
    let kb = Kb::new(&["claims[].outcome"], &fields);
    kb.migrate();
    let item = "  - id: c2\n    assertion: x\n";
    kb.edit(item, &format!("{item}    outcome: disputed\n"));
    kb.inline();
    let got = kb.get();
    assert!(
        got.meta_field_stale.is_empty(),
        "{:?}",
        got.meta_field_stale
    );
    assert!(got.kb_meta.unwrap().stale.is_empty());
    assert!(!claims(&kb)[1].verification.stale);
}

/// Inline writes the whole list again. Every time in it stays the value it was, so each item keeps
/// its hash, and what was said about `c2` or the whole list still holds.
#[test]
fn inline_keeps_a_plain_time_plain_and_every_check_as_it_was() {
    let quoted = format!("  - id: c3\n    assertion: \"{LATER}\"\n    at: \"{AT}\"\n");
    let list = format!("{}{}{quoted}", claim("c1", ""), claim("c2", ""));
    let flow = format!("{{id: c1, at: {AT}}}, {{id: c2, at: {AT}}}, {{id: c3, at: \"{AT}\"}}");
    for fields in [format!("claims:\n{list}"), format!("claims: [{flow}]\n")] {
        let kb = Kb::new(&["claims[].outcome"], &fields);
        let hashed = || {
            let raw = kb.file();
            parse_yaml_to_jcs_json(raw.split("---").nth(1).unwrap()).unwrap()["claims"].clone()
        };
        let before = hashed();
        let said = |id: &str, item: usize, verdict: &str, data: Value| {
            let hash = compute_item_value_hash("claims", &before[item]).unwrap();
            let mut rec = record(id, "claims", hash, data);
            rec["kind"] = json!("verification");
            rec["verdict"] = json!(verdict);
            rec["source_ref"] = json!("https://example.org/source");
            rec["data"]["source_key"] = json!("claims");
            rec["data"]["item_id"] = before[item]["id"].clone();
            rec
        };
        let whole = compute_field_value_hash("claims", &before).unwrap();
        kb.write_ledger(&[
            said("r-1", 0, "verified", json!({"outcome": "verified"})),
            said("r-2", 1, "wrong", json!({"read": "cached"})),
            said("r-3", 1, "verified", json!({})),
            said("r-4", 2, "verified", json!({"outcome": "verified"})),
            record("r-5", "claims", whole, json!({})),
        ]);
        let challenges = kb.get().epistemic.open_challenges;
        let about_c2 = claims(&kb).remove(1).verification;
        assert!(!about_c2.stale, "{about_c2:?}");

        kb.inline();
        let mut want = before.clone();
        want[0]["outcome"] = json!("verified");
        want[2]["outcome"] = json!("verified");
        assert_eq!(hashed(), want, "{}", kb.file());
        assert_eq!(kb.records().len(), 6, "only a marker:\n{}", kb.ledger());
        assert_eq!(claims(&kb).remove(1).verification, about_c2);
        assert_eq!(kb.get().epistemic.open_challenges, challenges);
        let current = kb.get().kb_meta.unwrap().current;
        assert!(current.contains(&"r-5".to_owned()), "{current:?}");
        kb.assert_nothing_stale();
    }
}

/// The entry file is written first. A run that stops there leaves values for the next one to mark.
#[test]
fn an_inline_that_stopped_before_the_ledger_is_finished_by_the_next() {
    let moved = "    outcome: verified\n    read: fetched\n";
    let fields = format!("claims:\n{}", claim("c1", moved));
    let kb = Kb::new(&["claims[].outcome", "claims[].read"], &fields);
    let before = frontmatter(&kb.file());
    kb.migrate();
    let ledger = kb.ledger();
    kb.declare(&["claims[].outcome"]);
    kb.inline();
    std::fs::write(kb.root.join(".kb/meta/n1.jsonl"), ledger).unwrap();
    let out = kb.inline();
    assert!(out.stale_records.is_empty(), "{out:?}");
    assert_eq!(kb.records().len(), 3, "{}", kb.ledger());
    kb.declare(&["claims[].outcome", "claims[].read"]);
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}

/// Inline marks the record that gave the newest outcome. An older one, stale by then, must not give
/// its outcome instead.
#[test]
fn claims_gives_the_newest_outcome_after_an_inline() {
    for at in [String::new(), format!("    at: {AT}\n")] {
        let fields = format!("claims:\n  - id: c1\n    assertion: old\n{at}    outcome: wrong\n");
        let kb = Kb::new(&["claims[].outcome"], &fields);
        kb.migrate();
        kb.edit(
            "    assertion: old\n",
            "    assertion: new\n    outcome: verified\n",
        );
        kb.migrate();
        let before = claims(&kb).remove(0).verification;
        assert_eq!(before.outcome.as_deref(), Some("verified"));
        assert!(!before.stale, "{before:?}");

        kb.inline();
        let item = &frontmatter(&kb.file())["claims"][0];
        assert_eq!(item["assertion"], "new");
        assert_eq!(item["outcome"], "verified");
        assert_eq!(claims(&kb).remove(0).verification, before);
    }
}

/// Writing the outcome back does not undo the check: who made it, when and against what still
/// shows, and it goes stale with the claim.
#[test]
fn claims_still_shows_a_check_whose_outcome_inline_wrote_back() {
    let fields = format!("claims:\n{}", claim("c1", ""));
    let utc = parse_yaml_to_jcs_json(&fields).unwrap()["claims"][0].clone();
    let kb = Kb::new(&["claims[].outcome"], &fields);
    let data = json!({"source_key": "claims", "item_id": "c1", "outcome": "verified"});
    let hash = compute_item_value_hash("claims", &utc).unwrap();
    let mut check = record("r-1", "claims", hash, data);
    check["kind"] = json!("verification");
    check["verdict"] = json!("verified");
    check["author"] = json!("ed");
    check["source_ref"] = json!("https://example.org/source");
    check["note"] = json!("read in full");
    kb.write_ledger(&[check]);
    let before = claims(&kb).remove(0).verification;
    assert_eq!(before.verifier.as_deref(), Some("ed"));
    assert_eq!(before.record_id.as_deref(), Some("r-1"));
    assert!(before.verified_at.is_some() && before.source_ref.is_some() && before.note.is_some());

    kb.inline();
    assert!(kb.file().contains("outcome: verified"), "{}", kb.file());
    assert_eq!(claims(&kb).remove(0).verification, before);

    kb.edit("assertion: x", "assertion: y");
    assert!(claims(&kb)[0].verification.stale);
}

/// Two sources cite one page, each with its own time. A record of one is not a record of the other,
/// whichever of the two hashes it holds and whether or not the sources have an `id:`.
#[test]
fn inline_restores_each_of_two_sources_that_share_a_url() {
    let source = |id: &str, title: &str, at: &str, moved: &str| {
        format!("  - title: {title}\n    url: https://example.org/a\n    at: {at}\n{id}{moved}")
    };
    let list = |ids: [&str; 2], times: [&str; 2], moved: [&str; 2]| {
        let first = source(ids[0], "A", times[0], moved[0]);
        let titles = if times[0] == times[1] { "B" } else { "A" };
        format!(
            "sources:\n{first}{}",
            source(ids[1], titles, times[1], moved[1])
        )
    };
    let declared = ["sources[].verified_by", "sources[].archive_url"];
    let values = [
        "    verified_by: ed\n    archive_url: web\n",
        "    verified_by: flo\n    archive_url: mail\n",
    ];
    let no_ids = ["", ""];
    let ids = ["    id: s1\n", "    id: s2\n"];
    // The sources differ in title, or only in the time.
    for (ids, times) in [
        (no_ids, [AT, AT]),
        (no_ids, [AT, LATER]),
        (ids, [AT, AT]),
        (ids, [AT, LATER]),
    ] {
        let bare = list(ids, times, ["", ""]);
        let want = frontmatter(&format!("---\n{}---\n", list(ids, times, values)));
        let utc = parse_yaml_to_jcs_json(&bare).unwrap()["sources"].clone();
        let written = want["sources"].clone();
        for hashed in [[&utc, &utc], [&utc, &written], [&written, &utc]] {
            for order in [[0, 1], [1, 0]] {
                let kb = Kb::new(&declared, &bare);
                kb.write_ledger(&order.map(|i| {
                    let hash = compute_item_value_hash("sources", &hashed[i][i]).unwrap();
                    let (by, archive) = [("ed", "web"), ("flo", "mail")][i];
                    let data = json!({
                        "source_key": "sources", "source_index": i, "verified_by": by, "archive_url": archive
                    });
                    let mut rec = record(&format!("r-{i}"), "sources", hash, data);
                    rec["source_ref"] = json!("https://example.org/a");
                    rec
                }));
                for (i, by) in ["ed", "flo"].into_iter().enumerate() {
                    let path = format!("/sources/{i}/verified_by");
                    assert_reads_agree(&kb, &path, Some(by), "");
                }

                // What is not written back yet is restated for the same source.
                kb.declare(&declared[..1]);
                let out = kb.inline();
                assert!(out.stale_records.is_empty(), "{out:?}");
                assert!(!kb.file().contains("archive_url: "), "{}", kb.file());
                kb.declare(&declared);
                kb.assert_nothing_stale();
                kb.inline();
                assert_eq!(frontmatter(&kb.file())["sources"], want["sources"]);
                kb.assert_nothing_stale();
                let after = (kb.file(), kb.ledger());
                kb.inline();
                assert_eq!((kb.file(), kb.ledger()), after, "a second inline");
            }
        }
    }

    // `fes migrate` moves them only when each has an `id:`.
    let kb = Kb::new(&declared, &list(ids, [AT, AT], values));
    let before = frontmatter(&kb.file());
    kb.migrate();
    assert!(!kb.file().contains("verified_by"), "{}", kb.file());
    kb.edit("title: A", "title: C");
    let out = kb.inline();
    assert_eq!(out.stale_records.len(), 1, "{out:?}");
    let got = frontmatter(&kb.file());
    assert_eq!(got["sources"][0].get("verified_by"), None);
    assert_eq!(got["sources"][1], before["sources"][1]);
    kb.edit("title: C", "title: A");
    kb.inline();
    assert_eq!(frontmatter(&kb.file()), before);
}
