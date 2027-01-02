#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A check of one item of a list does not retire the check of another.

use crate::meta_inline_markers::Kb;
use crate::sources_that_share_a_url::{record, record_of_s1, TWO, URL, WITH_ID};
use fes2_model::{
    EpistemicState, EpistemicSummary, MetaAppendRequest, MetaKind, MetaListRequest, MetaOutcome,
    Outcome, QueryRequest, Request, VerificationStatus, WhereClause,
};
use serde_json::{json, Value};

const A: &str = "https://example.org/a";
const B: &str = "https://example.org/b";
const SOURCES: &str = "sources:\n  - title: A\n    url: https://example.org/a\n  - title: B\n    url: https://example.org/b\n";
const CLAIMS: &str = "claims:\n  - id: c1\n    text: One\n  - id: c2\n    text: Two\n";

fn append(kb: &Kb, field: &str, source_ref: &str, data: Value) -> MetaOutcome {
    let Outcome::Meta(out) = kb
        .engine()
        .execute(Request::MetaAppend(MetaAppendRequest {
            id: "n1".into(),
            kind: MetaKind::Verification,
            author: "checker".into(),
            target: format!("field:{field}"),
            source_ref: Some(source_ref.into()),
            verdict: Some("verified".into()),
            data: serde_json::from_value(data).unwrap(),
            kb: None,
            quote: None,
            scope: None,
            resolved: false,
            supersedes: None,
            note: "Checked.".into(),
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Meta");
    };
    out
}

/// Checks one source, as in the ticket. Gives the id of the new record.
fn check_source(kb: &Kb, url: &str) -> String {
    let data = json!({"source_key": "sources", "item_id": url, "verified": true});
    last_id(&append(kb, "sources", url, data))
}

/// Checks one of two sources with the same URL.
fn check_twin(kb: &Kb, index: usize) -> String {
    let data =
        json!({"source_key": "sources", "item_id": URL, "source_index": index, "verified": true});
    last_id(&append(kb, "sources", URL, data))
}

fn check_claim(kb: &Kb, id: &str) -> String {
    let data = json!({"source_key": "claims", "item_id": id, "outcome": "verified"});
    last_id(&append(
        kb,
        "claims",
        "https://evidence.example.org/x",
        data,
    ))
}

fn last_id(out: &MetaOutcome) -> String {
    out.records.last().unwrap().record.id.clone()
}

/// The `supersedes` of each record in the ledger.
fn supersedes(kb: &Kb) -> Vec<Option<String>> {
    kb.records()
        .iter()
        .map(|r| r["supersedes"].as_str().map(str::to_owned))
        .collect()
}

/// What `fes meta list` calls each record, and the state of the entry.
fn listed(kb: &Kb) -> (Vec<&'static str>, EpistemicSummary) {
    kb.engine()
        .execute(Request::Sync {
            kb: None,
            embed: false,
        })
        .unwrap();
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
    let status = |s: &Option<VerificationStatus>| match s {
        Some(VerificationStatus::Fresh) => "fresh",
        Some(VerificationStatus::Stale { .. }) => "stale",
        Some(VerificationStatus::Superseded { .. }) => "superseded",
        None => "none",
    };
    let statuses = out
        .records
        .iter()
        .map(|r| status(&r.verification_status))
        .collect();
    (statuses, out.epistemic)
}

fn assert_listed(kb: &Kb, want: &[&str]) {
    let (got, epistemic) = listed(kb);
    assert_eq!(got, want, "{}", kb.ledger());
    let count = |s: &str| want.iter().filter(|w| **w == s).count();
    assert_eq!(epistemic.verified_anchors, count("fresh"));
    assert_eq!(epistemic.stale_anchors, count("stale"));
    let state = if count("stale") > 0 {
        EpistemicState::Stale
    } else {
        EpistemicState::Verified
    };
    assert_eq!(epistemic.state, state);
}

/// The value of `sub` for both items, in `meta_fields` and in `kb_meta`.
fn values(kb: &Kb, field: &str, sub: &str) -> [[Value; 2]; 2] {
    let got = kb.get();
    let of = |v: &Value| [0, 1].map(|i| v[i][sub].clone());
    [
        of(&got.meta_fields.unwrap()[field]),
        of(&got.kb_meta.unwrap().fields[field]),
    ]
}

#[test]
fn checks_of_two_sources_are_both_fresh() {
    let kb = Kb::new(&["sources[].verified"], SOURCES);
    check_source(&kb, A);
    check_source(&kb, B);
    assert_eq!(supersedes(&kb), [None, None]);
    assert_listed(&kb, &["fresh", "fresh"]);
    let both = [json!(true), json!(true)];
    assert_eq!(values(&kb, "sources", "verified"), [both.clone(), both]);
}

#[test]
fn checks_of_two_claims_are_both_fresh() {
    let kb = Kb::new(&["claims[].outcome"], CLAIMS);
    check_claim(&kb, "c1");
    check_claim(&kb, "c2");
    assert_listed(&kb, &["fresh", "fresh"]);
    let both = [json!("verified"), json!("verified")];
    assert_eq!(values(&kb, "claims", "outcome"), [both.clone(), both]);

    kb.edit("text: One", "text: Three");
    assert_listed(&kb, &["stale", "fresh"]);
    check_claim(&kb, "c1");
    assert_listed(&kb, &["superseded", "fresh", "fresh"]);
}

#[test]
fn an_edit_of_either_source_makes_the_entry_stale() {
    for (from, want) in [
        ("title: A", ["stale", "fresh"]),
        ("title: B", ["fresh", "stale"]),
    ] {
        let kb = Kb::new(&["sources[].verified"], SOURCES);
        check_source(&kb, A);
        check_source(&kb, B);
        kb.edit(from, "title: C");
        assert_listed(&kb, &want);
    }
}

#[test]
fn a_second_check_of_a_source_supersedes_the_first() {
    for edit in [false, true] {
        let kb = Kb::new(&["sources[].verified"], SOURCES);
        let first = check_source(&kb, A);
        check_source(&kb, B);
        if edit {
            kb.edit("title: A", "title: C");
        }
        check_source(&kb, A);
        assert_eq!(supersedes(&kb), [None, None, Some(first)], "edit: {edit}");
        assert_listed(&kb, &["superseded", "fresh", "fresh"]);
    }
}

/// Two sources with one URL are told apart by content, also when a check is made again.
#[test]
fn checks_of_sources_that_share_a_url_are_kept_apart() {
    for (index, title) in [(0, "title: A"), (1, "title: B")] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        let first = [check_twin(&kb, 0), check_twin(&kb, 1)];
        assert_listed(&kb, &["fresh", "fresh"]);
        kb.edit(title, "title: C");
        let mut want = ["fresh", "fresh", "fresh"];
        want[index] = "stale";
        assert_listed(&kb, &want[..2]);
        check_twin(&kb, index);
        assert_eq!(supersedes(&kb)[2].as_ref(), Some(&first[index]));
        want[index] = "superseded";
        assert_listed(&kb, &want);
    }
}

/// When both were edited, the entry stays stale until both sources are checked again. Nothing that
/// happens to the list afterwards brings an old check back.
#[test]
fn both_sources_that_share_a_url_can_be_edited_and_checked_again() {
    for order in [[0, 1], [1, 0]] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        check_twin(&kb, 0);
        check_twin(&kb, 1);
        kb.edit("title: A", "title: C");
        kb.edit("title: B", "title: D");
        check_twin(&kb, order[0]);
        let mut want = ["stale", "stale", "fresh"];
        want[order[0]] = "superseded";
        assert_listed(&kb, &want);
        check_twin(&kb, order[1]);
        let want = ["superseded", "superseded", "fresh", "fresh"];
        assert_listed(&kb, &want);
        assert_eq!(with_state(&kb, "stale"), 0);
        kb.edit(
            "sources:\n",
            "sources:\n  - title: N\n    url: https://example.org/n\n",
        );
        assert_listed(&kb, &want);
    }
}

/// How many entries `fes query --where verification.state=<state>` finds.
fn with_state(kb: &Kb, state: &str) -> usize {
    let Outcome::Query(out) = kb
        .engine()
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr(&format!("verification.state={state}")).unwrap(),
            ],
            ..Default::default()
        }))
        .unwrap()
    else {
        panic!("expected Outcome::Query");
    };
    out.hits.len()
}

fn twins(titles: &[&str]) -> String {
    let item = |t: &&str| format!("  - title: {t}\n    url: {URL}\n");
    format!("sources:\n{}", titles.iter().map(item).collect::<String>())
}

/// The position in an old record may be that of another source by now.
#[test]
fn a_check_does_not_retire_a_stale_one_after_the_sources_were_reordered() {
    for (titles, a, others) in [
        (vec!["D", "A"], 1, vec![0]),
        (vec!["N", "A", "D"], 1, vec![0, 2]),
    ] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        check_twin(&kb, 1);
        kb.write(&twins(&titles));
        check_twin(&kb, a);
        assert_eq!(supersedes(&kb), [None, None]);
        assert_listed(&kb, &["stale", "fresh"]);
        for index in others {
            check_twin(&kb, index);
        }
        let (got, epistemic) = listed(&kb);
        assert_eq!(got[0], "superseded");
        assert_eq!(epistemic.state, EpistemicState::Verified);
    }
}

/// The source that was checked has another URL now, so its check is not one of the source beside it.
#[test]
fn a_source_that_shared_a_url_keeps_its_stale_check_when_its_url_changes() {
    let moved = "sources:\n  - title: A\n    url: https://example.org/a\n  - title: B\n    url: https://example.org/b\n";
    for order in [[0, 1], [1, 0]] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        let mut want = Vec::new();
        for index in order {
            check_twin(&kb, index);
            want.push(["fresh", "stale"][index]);
        }
        kb.write(moved);
        assert_listed(&kb, &want);
        check_source(&kb, A);
        for status in want.iter_mut().filter(|s| **s == "fresh") {
            *status = "superseded";
        }
        want.push("fresh");
        assert_listed(&kb, &want);
    }
}

/// The source beside it is gone, and its stale check is not one of the source that took its place.
#[test]
fn the_check_of_a_removed_source_is_not_one_of_the_source_that_shared_its_url() {
    let kb = Kb::new(&["sources[].verified"], TWO);
    check_twin(&kb, 0);
    check_twin(&kb, 1);
    kb.write(&twins(&["B"]));
    assert_listed(&kb, &["stale", "fresh"]);
}

/// A source that is alone with its URL is the same source after a move, an edit or a new `id:`.
#[test]
fn a_second_check_supersedes_the_first_after_a_move_or_a_new_id() {
    let one = "sources:\n  - title: A\n    url: https://example.org/a\n";
    let moved = "sources:\n  - title: N\n    url: https://example.org/n\n  - title: C\n    url: https://example.org/a\n";
    for (now, item_id, index) in [(moved, URL, 1), (WITH_ID, "s1", 0)] {
        let kb = Kb::new(&["sources[].verified"], one);
        check_twin(&kb, 0);
        kb.write(now);
        assert_listed(&kb, &["stale"]);
        let data = json!({"source_key": "sources", "item_id": item_id, "source_index": index});
        append(&kb, "sources", URL, data);
        assert_listed(&kb, &["superseded", "fresh"]);
    }
}

/// Without `supersedes` too, a move does not bring back a check that a newer one replaced.
#[test]
fn readers_keep_the_newest_check_after_a_move_without_supersedes() {
    let kb = Kb::new(&["sources[].verified"], &twins(&["A"]));
    check_twin(&kb, 0);
    kb.edit("title: A", "title: C");
    check_twin(&kb, 0);
    let mut records = kb.records();
    records[1].as_object_mut().unwrap().remove("supersedes");
    kb.write_ledger(&records);
    kb.edit(
        "sources:\n",
        "sources:\n  - title: N\n    url: https://example.org/n\n",
    );
    assert_listed(&kb, &["superseded", "fresh"]);
}

/// An `id:` names one item wherever it is, so a position in the record does not matter.
#[test]
fn a_check_by_id_supersedes_the_first_after_a_move_and_an_edit() {
    let kb = Kb::new(&["sources[].verified"], WITH_ID);
    let data = json!({"source_key": "sources", "item_id": "s1", "source_index": 0});
    append(&kb, "sources", URL, data);
    kb.write("sources:\n  - title: N\n    url: https://example.org/n\n  - id: s1\n    title: C\n    url: https://example.org/a\n");
    check_source(&kb, "s1");
    assert_listed(&kb, &["superseded", "fresh"]);
}

/// The first check of a source must not hide that the one beside it changed after its check.
#[test]
fn a_first_check_does_not_retire_the_stale_check_of_a_source_with_the_same_url() {
    for with_index in [true, false] {
        let kb = Kb::new(&["sources[].verified"], TWO);
        let mut of_b = record("r-b", "checker", 1, "B");
        if !with_index {
            of_b["data"].as_object_mut().unwrap().remove("source_index");
        }
        kb.write_ledger(&[of_b]);
        kb.edit("title: B", "title: D");
        check_twin(&kb, 0);
        assert_eq!(supersedes(&kb), [None, None]);
        assert_listed(&kb, &["stale", "fresh"]);
        // Only the edited source is left, so the old check was about it.
        check_twin(&kb, 1);
        assert_eq!(supersedes(&kb)[2].as_deref(), Some("r-b"));
        assert_listed(&kb, &["superseded", "fresh", "fresh"]);
    }
}

/// Pyrite names a source by its URL, `fes` by its `id:`, and both mean one source.
#[test]
fn a_check_supersedes_one_that_names_the_same_source_in_another_way() {
    for edit in [false, true] {
        let kb = Kb::new(&["sources[].verified"], WITH_ID);
        kb.write_ledger(&[record_of_s1("r-1", None, json!({"verified": true}))]);
        if edit {
            kb.edit("title: A", "title: C");
        }
        check_source(&kb, "s1");
        assert_eq!(supersedes(&kb), [None, Some("r-1".to_owned())]);
        assert_listed(&kb, &["superseded", "fresh"]);
    }
}

/// Another tool may write no `supersedes`. The newest check of each item still counts alone.
#[test]
fn readers_keep_the_newest_check_of_each_item_without_supersedes() {
    let kb = Kb::new(&["sources[].verified"], SOURCES);
    for url in [A, B, A] {
        check_source(&kb, url);
    }
    kb.edit("title: A", "title: C");
    check_source(&kb, A);
    let mut records = kb.records();
    for rec in &mut records {
        rec.as_object_mut().unwrap().remove("supersedes");
    }
    kb.write_ledger(&records);
    assert_listed(&kb, &["superseded", "fresh", "superseded", "fresh"]);
}

/// A check of the whole list is about more than one item, so neither replaces the other.
#[test]
fn a_check_of_the_whole_list_and_of_one_item_are_separate() {
    let kb = Kb::new(&["sources[].verified"], SOURCES);
    let whole = last_id(&append(&kb, "sources", A, json!({})));
    check_source(&kb, A);
    assert_listed(&kb, &["fresh", "fresh"]);
    append(&kb, "sources", B, json!({}));
    assert_eq!(supersedes(&kb), [None, None, Some(whole)]);
    assert_listed(&kb, &["superseded", "fresh", "fresh"]);
    kb.edit("title: B", "title: C");
    assert_listed(&kb, &["superseded", "fresh", "stale"]);
}

/// Without the list there is no item to find, but the two checks are still of two sources.
#[test]
fn checks_of_removed_sources_are_both_stale() {
    for left in ["", "sources: []\n", "sources:\n"] {
        let kb = Kb::new(&["sources[].verified"], SOURCES);
        check_source(&kb, A);
        check_source(&kb, B);
        kb.write(left);
        assert_listed(&kb, &["stale", "stale"]);
    }
}
