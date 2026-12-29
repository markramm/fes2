#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Moving declared meta between an entry file and `.kb/meta/` is not a check, so it must leave the
//! entry's epistemic state as it was, whichever tool moved it.

use fes2_engine::Engine;
use fes2_model::{
    compute_item_value_hash, ClaimVerificationState, ClaimsRequest, EpistemicState,
    EpistemicSummary, GetRequest, MetaAppendRequest, MetaInlineRequest, MetaKind, MetaListRequest,
    MigrateRequest, Outcome, PatchOp, PatchRequest, QueryRequest, Request, VerificationStatus,
    WhereClause,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const KB_YAML: &str = "version: 1\nmeta_format_version: 1\nname: moves\ntypes:\n  event:\n    dir: events\n    meta_fields:\n      - sources[].verified\n      - sources[].verified_date\n      - sources[].verified_by\n      - claims[].outcome\n      - claims[].read\n";

/// Entry id, its list field, the item's own keys, and the sub-keys that move.
type Row = (&'static str, &'static str, Value, Value);

fn rows() -> Vec<Row> {
    let source = || json!({"title": "A", "url": "https://example.org/a"});
    let claim = || json!({"id": "c1", "value": "V", "url": "https://example.org/a"});
    vec![
        ("src-true", "sources", source(), json!({"verified": true})),
        ("src-false", "sources", source(), json!({"verified": false})),
        (
            "src-dated",
            "sources",
            source(),
            json!({"verified": true, "verified_date": "2026-02-01", "verified_by": "ana"}),
        ),
        (
            "claim-verified",
            "claims",
            claim(),
            json!({"outcome": "verified"}),
        ),
        (
            "claim-wrong",
            "claims",
            claim(),
            json!({"outcome": "wrong"}),
        ),
    ]
}

fn entry_text(id: &str, field: &str, item: &Value, moved: Option<&Value>) -> String {
    let mut item = item.as_object().unwrap().clone();
    if let Some(moved) = moved {
        item.extend(moved.as_object().unwrap().clone());
    }
    let lines: Vec<String> = item.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    format!(
        "---\nid: {id}\ntype: event\ntitle: {id}\n{field}:\n  - {}\n---\n\nBody.\n",
        lines.join("\n    ")
    )
}

/// Writes the KB with every value still in the entry files.
fn write_kb(dir: &Path) {
    std::fs::create_dir_all(dir.join("events")).unwrap();
    std::fs::write(dir.join("kb.yaml"), KB_YAML).unwrap();
    for (id, field, item, moved) in rows() {
        let text = entry_text(id, field, &item, Some(&moved));
        std::fs::write(dir.join(format!("events/{id}.md")), text).unwrap();
    }
}

/// Writes the files and ledgers that `pyrite kb meta move` leaves behind.
fn move_like_pyrite(dir: &Path) {
    std::fs::create_dir_all(dir.join(".kb/meta")).unwrap();
    for (n, (id, field, item, moved)) in rows().into_iter().enumerate() {
        let text = entry_text(id, field, &item, None);
        std::fs::write(dir.join(format!("events/{id}.md")), text).unwrap();
        let mut data = json!({"source_key": field, "restore": []});
        data.as_object_mut()
            .unwrap()
            .extend(moved.as_object().unwrap().clone());
        let mut rec = json!({
            "id": format!("r-{n}"), "ts": "2026-02-01T09:00:00Z", "author": "pyrite kb meta",
            "kind": "verification", "target": format!("field:{field}"),
            "note": "moved out of the entry file by pyrite kb meta move",
            "value_hash": compute_item_value_hash(field, &item).unwrap(),
        });
        if field == "sources" {
            data["source_index"] = json!(0);
            rec["source_ref"] = item["url"].clone();
        } else {
            data["claim_index"] = json!(0);
            data["item_id"] = item["id"].clone();
        }
        rec["data"] = data;
        std::fs::write(dir.join(format!(".kb/meta/{id}.jsonl")), format!("{rec}\n")).unwrap();
    }
}

fn move_with_fes(dir: &Path, engine: &Engine) {
    engine
        .execute(Request::Migrate(MigrateRequest {
            source: dir.to_path_buf(),
            in_place: true,
            force: true,
            ..MigrateRequest::default()
        }))
        .unwrap();
}

fn fixture() -> (TempDir, PathBuf, Engine) {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().join("moves");
    write_kb(&dir);
    let engine = Engine::new(&dir).with_cache_dir(tmp.path().join("cache"));
    (tmp, dir, engine)
}

fn get(engine: &Engine, id: &str) -> fes2_model::EntryProjection {
    let Outcome::Entry(got) = engine
        .execute(Request::Get(GetRequest {
            id: id.into(),
            with_meta_fields: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    *got
}

fn states(engine: &Engine) -> BTreeMap<&'static str, EpistemicSummary> {
    rows()
        .into_iter()
        .map(|(id, ..)| (id, get(engine, id).epistemic))
        .collect()
}

fn assert_moved_values_still_read(engine: &Engine) {
    for (id, field, _, moved) in rows() {
        let fields = get(engine, id).meta_fields.unwrap();
        for (key, value) in moved.as_object().unwrap() {
            assert_eq!(&fields[field][0][key], value, "{id} {key}");
        }
    }
}

fn verify(engine: &Engine, author: &str, data: BTreeMap<String, Value>) -> fes2_model::MetaOutcome {
    let Outcome::Meta(meta) = engine
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "src-true".into(),
            author: author.into(),
            kind: MetaKind::Verification,
            target: "field:sources".into(),
            quote: None,
            source_ref: Some("https://example.org/a".into()),
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data,
            note: "Read the source".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    meta
}

#[test]
fn moving_values_and_back_leaves_every_epistemic_state_alone() {
    for tool in ["fes", "pyrite"] {
        let (_tmp, dir, engine) = fixture();
        let before = states(&engine);
        assert!(before
            .values()
            .all(|e| e.state == EpistemicState::Unverified));

        if tool == "fes" {
            move_with_fes(&dir, &engine);
        } else {
            move_like_pyrite(&dir);
        }
        let file = std::fs::read_to_string(dir.join("events/src-true.md")).unwrap();
        assert!(!file.contains("verified"), "{tool}: {file}");
        assert_moved_values_still_read(&engine);
        assert_eq!(states(&engine), before, "after the move by {tool}");

        engine
            .execute(Request::MetaInline(MetaInlineRequest {
                kb: None,
                id: None,
                dry_run: false,
            }))
            .unwrap();
        let file = std::fs::read_to_string(dir.join("events/src-true.md")).unwrap();
        assert!(file.contains("verified: true"), "{tool}: {file}");
        assert_eq!(states(&engine), before, "after inline of the {tool} ledger");
    }
}

#[test]
fn editing_a_source_after_a_move_does_not_make_the_entry_stale() {
    for tool in ["fes", "pyrite"] {
        let (_tmp, dir, engine) = fixture();
        if tool == "fes" {
            move_with_fes(&dir, &engine);
        } else {
            move_like_pyrite(&dir);
        }
        let path = dir.join("events/src-true.md");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("title: \"A\"", "title: \"B\"")).unwrap();

        let got = get(&engine, "src-true");
        assert_eq!(got.fields["sources"][0]["title"], "B", "{tool}");
        assert_eq!(got.epistemic.state, EpistemicState::Unverified, "{tool}");
        assert_eq!(got.epistemic.stale_anchors, 0, "{tool}");
    }
}

#[test]
fn a_check_recorded_after_a_move_counts_and_keeps_the_moved_values() {
    for tool in ["fes", "pyrite"] {
        let (_tmp, dir, engine) = fixture();
        if tool == "fes" {
            move_with_fes(&dir, &engine);
        } else {
            move_like_pyrite(&dir);
        }
        let meta = verify(&engine, "ana", BTreeMap::new());
        assert_eq!(meta.epistemic.state, EpistemicState::Verified, "{tool}");
        assert_eq!(meta.epistemic.verified_anchors, 1, "{tool}");
        let added = &meta.records.last().unwrap().record;
        assert_eq!(added.supersedes, None, "{tool}: a check replaces no value");
        assert_moved_values_still_read(&engine);
    }
}

#[test]
fn a_record_that_says_verified_false_is_not_a_passed_check() {
    let (_tmp, _dir, engine) = fixture();
    let data = |v: bool| BTreeMap::from([("verified".to_owned(), Value::Bool(v))]);
    let failed = verify(&engine, "ana", data(false));
    assert_eq!(failed.epistemic.state, EpistemicState::Unverified);
    let passed = verify(&engine, "ana", data(true));
    assert_eq!(passed.epistemic.state, EpistemicState::Verified);
}

fn claim_state(engine: &Engine) -> ClaimVerificationState {
    let Outcome::Claims(out) = engine
        .execute(Request::Claims(ClaimsRequest {
            id: "claim-verified".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    out.claims[0].verification.clone()
}

#[test]
fn claims_do_not_name_the_moving_tool_as_the_verifier() {
    for tool in ["fes", "pyrite"] {
        let (_tmp, dir, engine) = fixture();
        if tool == "fes" {
            move_with_fes(&dir, &engine);
        } else {
            move_like_pyrite(&dir);
        }
        let state = claim_state(&engine);
        assert_eq!(state.outcome.as_deref(), Some("verified"), "{tool}");
        assert_eq!(state.verifier, None, "{tool}");
        assert_eq!(
            state.verified_at, None,
            "{tool}: the move's time is no check"
        );
    }
}

#[test]
fn a_dry_run_patch_after_a_move_predicts_no_stale_state() {
    let (_tmp, dir, engine) = fixture();
    move_like_pyrite(&dir);
    let Outcome::Write(out) = engine
        .execute(Request::Patch(PatchRequest {
            id: "src-true".into(),
            ops: vec![PatchOp::Set {
                field: "sources".into(),
                value: json!([{"title": "B", "url": "https://example.org/a"}]),
            }],
            dry_run: true,
            ..PatchRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Write");
    };
    assert_ne!(out.epistemic_state, EpistemicState::Stale);
}

#[test]
fn a_failed_check_does_not_replace_the_passed_one_it_follows() {
    let (_tmp, _dir, engine) = fixture();
    let passed = verify(&engine, "ana", BTreeMap::new());
    assert_eq!(passed.epistemic.verified_anchors, 1);
    let data = BTreeMap::from([("verified".to_owned(), Value::Bool(false))]);
    let failed = verify(&engine, "bob", data);
    let added = &failed.records.last().unwrap().record;
    assert_eq!(added.supersedes, None, "as with verdict 'unconfirmed'");
    assert_eq!(failed.epistemic.verified_anchors, 1);
}

#[test]
fn a_stale_moved_outcome_does_not_take_the_time_of_another_record() {
    let (_tmp, dir, engine) = fixture();
    move_like_pyrite(&dir);
    let path = dir.join("events/claim-verified.md");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("value: \"V\"", "value: \"W\"")).unwrap();
    let ledger = dir.join(".kb/meta/claim-verified.jsonl");
    let comment = json!({
        "id": "c-1", "ts": "2026-03-05T09:00:00Z", "author": "ana", "kind": "comment",
        "target": "field:claims", "note": "", "data": {"source_key": "claims", "item_id": "c1", "read": "full"},
    });
    let moved = std::fs::read_to_string(&ledger).unwrap();
    std::fs::write(&ledger, format!("{moved}{comment}\n")).unwrap();

    let state = claim_state(&engine);
    assert!(state.stale);
    assert_eq!(state.read.as_deref(), Some("full"));
    assert_ne!(state.record_id.as_deref(), Some("c-1"));
    assert_eq!(state.verified_at, None);
}

/// `pyrite kb meta inline --field` restates the values it leaves in the ledger in a new record.
#[test]
fn a_moved_record_still_retires_the_one_it_supersedes() {
    let (_tmp, dir, engine) = fixture();
    move_like_pyrite(&dir);
    let ledger = dir.join(".kb/meta/src-dated.jsonl");
    let moved = std::fs::read_to_string(&ledger).unwrap();
    let mut restated: Value = serde_json::from_str(&moved).unwrap();
    restated["supersedes"] = restated["id"].take();
    restated["id"] = json!("r-restated");
    restated["data"]
        .as_object_mut()
        .unwrap()
        .remove("verified_by");
    std::fs::write(&ledger, format!("{moved}{restated}\n")).unwrap();

    let Outcome::Meta(meta) = engine
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: "src-dated".into(),
            kind: None,
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected Meta");
    };
    assert_eq!(
        meta.records[0].verification_status,
        Some(VerificationStatus::Superseded {
            superseded_by: "r-restated".into()
        })
    );
    let Outcome::Query(query) = engine
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("verification.state=superseded").unwrap()],
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    let ids: Vec<&str> = query.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, ["src-dated"]);
    assert_eq!(meta.epistemic.verified_anchors, 0);
}

#[test]
fn a_moved_claim_keeps_the_check_time_its_item_gives() {
    let (_tmp, dir, engine) = fixture();
    let path = dir.join("events/claim-verified.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let dated = text.replace("value: \"V\"", "value: \"V\"\n    verified_at: 2025-03-01");
    assert_ne!(dated, text);
    std::fs::write(&path, dated).unwrap();
    move_with_fes(&dir, &engine);

    let state = claim_state(&engine);
    assert_eq!(state.outcome.as_deref(), Some("verified"));
    let at = state.verified_at.map(|t| t.to_rfc3339());
    assert_eq!(at.as_deref(), Some("2025-03-01T00:00:00+00:00"));
}
