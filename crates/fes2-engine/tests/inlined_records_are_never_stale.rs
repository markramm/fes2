#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A record that an `inlined` marker names is history (`docs/meta-format.md` 5.1), so `meta list`,
//! the epistemic state, `lint` and queries on `verification.state` must not call it stale.

use crate::meta_inline_markers::Kb;
use fes2_model::{
    compute_field_value_hash, EpistemicState, LintRequest, MetaAppendRequest, MetaKind,
    MetaListRequest, MetaOutcome, Outcome, QueryRequest, Request, VerificationStatus, WhereClause,
};
use serde_json::{json, Value};

const IN_FILE: &str = "provenance:\n  model: m1\n  agent_confidence: 0.5\n";

fn check(id: &str, over: &Value) -> Value {
    json!({
        "id": id, "ts": "2026-02-01T09:00:00Z", "author": "ana", "kind": "verification",
        "target": "field:provenance", "note": "Read the source",
        "source_ref": "https://example.org/a",
        "value_hash": compute_field_value_hash("provenance", over).unwrap(),
    })
}

fn marker(id: &str, named: &[&str]) -> Value {
    json!({
        "id": id, "ts": "2026-02-02T09:00:00Z", "author": "pyrite kb meta", "kind": "work_log",
        "target": "entry", "note": "", "verdict": "inlined", "data": {"inlined": named},
    })
}

fn before() -> Value {
    json!({"model": "m1"})
}

fn now() -> Value {
    json!({"model": "m1", "agent_confidence": 0.5})
}

fn kb(records: &[Value]) -> Kb {
    let kb = Kb::new(&["provenance.agent_confidence"], IN_FILE);
    kb.write_ledger(records);
    kb
}

fn meta_list(kb: &Kb, stale_only: bool) -> MetaOutcome {
    let Outcome::Meta(out) = kb
        .engine()
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "n1".into(),
            kind: None,
            stale_only,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    out
}

fn stale_warnings(kb: &Kb) -> usize {
    let Outcome::Lint(out) = kb
        .engine()
        .execute(Request::Lint(LintRequest::default()))
        .unwrap()
    else {
        panic!("expected Lint");
    };
    out.findings
        .iter()
        .filter(|f| f.rule == "stale_verification")
        .count()
}

fn hits(kb: &Kb, clause: &str) -> usize {
    let Outcome::Query(out) = kb
        .engine()
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr(clause).unwrap()],
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    out.hits.len()
}

fn retired_by(id: &str) -> Option<VerificationStatus> {
    Some(VerificationStatus::Superseded {
        superseded_by: id.into(),
    })
}

fn assert_no_stale_anchor(kb: &Kb) {
    assert!(meta_list(kb, true).records.is_empty());
    let epistemic = kb.get().epistemic;
    assert_eq!(epistemic.stale_anchors, 0);
    assert_ne!(epistemic.state, EpistemicState::Stale);
    assert_eq!(stale_warnings(kb), 0);
}

fn assert_nothing_stale(kb: &Kb) {
    assert_no_stale_anchor(kb);
    assert_eq!(hits(kb, "verification.state=stale"), 0);
}

fn assert_one_stale(kb: &Kb) {
    assert_eq!(meta_list(kb, true).records.len(), 1);
    let epistemic = kb.get().epistemic;
    assert_eq!(epistemic.stale_anchors, 1);
    assert_eq!(epistemic.state, EpistemicState::Stale);
    assert_eq!(stale_warnings(kb), 1);
    assert_eq!(hits(kb, "verification.state=stale"), 1);
}

#[test]
fn a_record_a_marker_names_is_stale_to_no_reader() {
    let kb = kb(&[check("r-1", &before()), marker("r-2", &["r-1"])]);
    assert_nothing_stale(&kb);
    let listed = meta_list(&kb, false);
    assert_eq!(listed.records[0].verification_status, retired_by("r-2"));
    assert_eq!(listed.epistemic.state, EpistemicState::Unverified);
    assert_eq!(hits(&kb, "verification.state=superseded"), 1);
    let kb_meta = kb.get().kb_meta.unwrap();
    assert_eq!(kb_meta.history, ["r-1", "r-2"], "the readers agree");
}

#[test]
fn a_record_written_after_the_marker_is_still_checked() {
    let old = [check("r-1", &before()), marker("r-2", &["r-1"])];
    let with = |over: &Value| kb(&[&old[..], &[check("r-3", over)]].concat());

    let fresh = with(&now());
    assert_nothing_stale(&fresh);
    assert_eq!(fresh.get().epistemic.state, EpistemicState::Verified);
    assert_eq!(fresh.get().epistemic.verified_anchors, 1);

    assert_one_stale(&with(&json!({"model": "m0"})));
}

#[test]
fn a_marker_retires_only_earlier_records_that_it_names() {
    assert_one_stale(&kb(&[check("r-1", &before()), marker("r-2", &["r-9"])]));
    assert_one_stale(&kb(&[marker("r-2", &["r-1"]), check("r-1", &before())]));
}

/// `r-1` replaced `r-0` as the newer check of the same anchor. Once a marker retires `r-1`, `r-0`
/// is the newest check left, so it is in force again and every reader says so.
#[test]
fn a_check_counts_again_when_a_marker_retires_the_one_that_replaced_it() {
    let kb = kb(&[
        check("r-0", &now()),
        check("r-1", &now()),
        marker("r-2", &["r-1"]),
    ]);
    assert_nothing_stale(&kb);
    let listed = meta_list(&kb, false);
    assert_eq!(
        listed.records[0].verification_status,
        Some(VerificationStatus::Fresh)
    );
    assert_eq!(listed.records[1].verification_status, retired_by("r-2"));
    assert_eq!(listed.epistemic.state, EpistemicState::Verified);
    assert_eq!(listed.epistemic.verified_anchors, 1);

    kb.edit("agent_confidence: 0.5", "agent_confidence: 0.6");
    assert_one_stale(&kb);
    assert_eq!(meta_list(&kb, true).records[0].record.id, "r-0");
    let kb_meta = kb.get().kb_meta.unwrap();
    assert_eq!(kb_meta.stale, ["r-0"], "the readers agree");
    assert_eq!(kb_meta.history, ["r-1", "r-2"]);
}

/// Only the newest check left counts, and a marker does not undo an explicit `supersedes`.
#[test]
fn a_marker_brings_back_only_the_newest_check_it_leaves() {
    let kb_of_three = kb(&[
        check("r-0", &json!({"model": "m0"})),
        check("r-1", &now()),
        check("r-2", &now()),
        marker("r-3", &["r-2"]),
    ]);
    assert_no_stale_anchor(&kb_of_three);
    let listed = meta_list(&kb_of_three, false);
    assert_eq!(listed.records[0].verification_status, retired_by("r-1"));
    assert_eq!(listed.epistemic.state, EpistemicState::Verified);

    let mut newer = check("r-1", &now());
    newer["supersedes"] = json!("r-0");
    let explicit = kb(&[check("r-0", &before()), newer, marker("r-2", &["r-1"])]);
    assert_nothing_stale(&explicit);
    let listed = meta_list(&explicit, false);
    assert_eq!(listed.records[0].verification_status, retired_by("r-1"));
    assert_eq!(listed.epistemic.state, EpistemicState::Unverified);
}

/// Checking again clears the warning for every reader only if the new check supersedes the one in
/// force, not the marked one.
#[test]
fn a_new_check_supersedes_the_one_in_force_and_not_the_marked_one() {
    let kb = kb(&[
        check("r-1", &before()),
        check("r-2", &before()),
        marker("r-3", &["r-2"]),
    ]);
    assert_one_stale(&kb);
    kb.engine()
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "n1".into(),
            author: "ana".into(),
            kind: MetaKind::Verification,
            target: "field:provenance".into(),
            quote: None,
            source_ref: Some("https://example.org/a".into()),
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: std::collections::BTreeMap::new(),
            note: "Read the source again".into(),
        }))
        .unwrap();
    let listed = meta_list(&kb, false);
    assert_eq!(listed.records[3].record.supersedes.as_deref(), Some("r-1"));
    assert_eq!(listed.epistemic.state, EpistemicState::Verified);
    assert_nothing_stale(&kb);
    assert!(kb.get().kb_meta.unwrap().stale.is_empty());
}

/// History is neither current nor stale, so a marked check that still matches the file is not
/// counted as passed.
#[test]
fn a_marked_check_that_still_matches_does_not_count_as_passed() {
    let unmarked = kb(&[check("r-1", &now())]);
    assert_eq!(unmarked.get().epistemic.verified_anchors, 1);

    let marked = kb(&[check("r-1", &now()), marker("r-2", &["r-1"])]);
    assert_nothing_stale(&marked);
    let epistemic = marked.get().epistemic;
    assert_eq!(epistemic.verified_anchors, 0);
    assert_eq!(epistemic.state, EpistemicState::Unverified);
}
