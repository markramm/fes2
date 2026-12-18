#![allow(clippy::unwrap_used)]

use fes2_engine::Engine;
use fes2_model::{
    ClaimsRequest, ErrorCode, GetRequest, KbSchema, MigrateRequest, OrientRequest, Outcome,
    PatchOp, PatchRequest, QueryRequest, Request, SchemaRequest, WhereClause,
};
use serde_json::json;
use std::path::PathBuf;
use tempfile::TempDir;

const KB_YAML: &str = r#"version: 2
name: research
meta_format_version: 1
types:
  event:
    default_path: "events/{id}.md"
    meta_fields:
      - claims[].outcome
      - claims[].read
      - claims[].checked
      - claims[].verified_by
    fields:
      status: { type: select, options: [draft, review, published], default: draft }
      priority: { type: number }
      claims: { type: list, detail: true }
      sources: { type: list, detail: true }
      updates: { type: list, detail: true }
orient_profiles:
  default_brief:
    budget_words: 2000
    sections:
      - name: focal
        source: entry
        id: "{id}"
  fact_check:
    budget_words: 2000
    fields: [claims, sources]
    sections:
      - name: focal
        source: entry
        id: "{id}"
"#;

const EVENT_MD: &str = r#"---
id: ev-1
title: Bond Issuance Audit
type: event
status: review
priority: 9
claims:
  - id: c1
    type: amount
    value: "Obligated $13M in Q3 2026"
    url: https://example.gov/filing-1
    read: fetched
    outcome: verified
    verified_by: auditor-a
  - id: c2
    type: date
    value: "Signed on 2026-07-15"
    url: https://example.gov/filing-2
    read: pending
    outcome: unconfirmed
  - id: c3
    type: amount
    value: "Reserve balance of $2.5M"
    url: https://example.gov/filing-3
sources:
  - url: https://example.gov/filing-1
    title: Filing 1
updates:
  - date: "2026-08-01"
    note: Initial intake
---
# Summary

Core event body prose.
"#;

const PLAIN_MD: &str = r#"---
id: ev-plain
title: Minimal Event
type: event
status: draft
priority: 1
---
Short body without claims or meta.
"#;

fn seed_kb() -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("research");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("events")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), KB_YAML).unwrap();
    std::fs::write(kb_dir.join("events/ev-1.md"), EVENT_MD).unwrap();
    std::fs::write(kb_dir.join("events/ev-plain.md"), PLAIN_MD).unwrap();
    (tmp, kb_dir, cache_dir)
}

#[test]
fn detail_true_parses_surfaces_in_schema_and_stays_queryable() {
    let schema = KbSchema::parse_yaml(KB_YAML).unwrap();
    let event = &schema.types["event"];
    assert!(event.fields["claims"].detail);
    assert!(event.fields["sources"].detail);
    assert!(event.fields["updates"].detail);
    assert!(!event.fields["status"].detail);
    assert_eq!(
        schema.orient_profiles["fact_check"].fields,
        vec!["claims".to_owned(), "sources".to_owned()]
    );

    let (_tmp, kb_dir, cache_dir) = seed_kb();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    let Outcome::Schema(sc) = eng
        .execute(Request::Schema(SchemaRequest::default()))
        .unwrap()
    else {
        panic!("expected Schema");
    };
    let ev_fields = &sc.kbs[0].types["event"].fields;
    assert!(ev_fields["sources"].contains("(detail)"));
    assert!(ev_fields["claims"].contains("(detail)"));
    assert!(!ev_fields["status"].contains("(detail)"));

    // Detail fields remain indexed and usable in query --where and --fields.
    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("status=review").unwrap()],
            fields: vec!["status".into(), "sources".into()],
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    assert_eq!(q.total, 1);
    assert!(q.hits[0].fields.contains_key("sources"));
    assert_eq!(q.hits[0].fields["status"], json!("review"));
}

fn seed_migrated_kb() -> (TempDir, PathBuf, PathBuf, Engine) {
    let (tmp, kb_dir, cache_dir) = seed_kb();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Migrate(MigrateRequest {
        source: kb_dir.clone(),
        in_place: true,
        force: true,
        ..MigrateRequest::default()
    }))
    .unwrap();
    (tmp, kb_dir, cache_dir, eng)
}

#[test]
fn get_omits_detail_fields_and_meta_by_default_and_honors_include() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated_kb();

    // 1. Default get omits claims, sources, updates, and meta_tail.
    let Outcome::Entry(def) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(!def.fields.contains_key("claims"));
    assert!(!def.fields.contains_key("sources"));
    assert!(!def.fields.contains_key("updates"));
    assert_eq!(def.fields["status"], json!("review"));
    assert!(def.meta_tail.is_empty());
    assert_eq!(
        def.omitted,
        vec![
            "claims".to_owned(),
            "sources".to_owned(),
            "updates".to_owned(),
            "meta_tail".to_owned()
        ]
    );

    // 2. Entry without detail fields or meta records has empty omitted.
    let Outcome::Entry(plain) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-plain".into(),
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(plain.omitted.is_empty());

    // 3. --include claims,meta includes claims and meta_tail while still omitting sources & updates.
    let Outcome::Entry(inc) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include: vec!["claims".into(), "meta".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(inc.fields.contains_key("claims"));
    assert!(!inc.fields.contains_key("sources"));
    assert!(!inc.meta_tail.is_empty());
    assert_eq!(
        inc.omitted,
        vec!["sources".to_owned(), "updates".to_owned()]
    );

    // 4. --include all includes everything with empty omitted.
    let Outcome::Entry(all) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include: vec!["all".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(all.fields.contains_key("claims"));
    assert!(all.fields.contains_key("sources"));
    assert!(all.fields.contains_key("updates"));
    assert!(!all.meta_tail.is_empty());
    assert!(all.omitted.is_empty());
}

#[test]
fn get_fields_projection_with_meta_fields_and_conflict_rejection() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated_kb();

    // --fields projects exact keys (and opts in a detail field if named).
    let Outcome::Entry(proj) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            fields: vec!["status".into(), "claims".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert_eq!(proj.fields.len(), 2);
    assert_eq!(proj.fields["status"], json!("review"));
    assert!(proj.fields.contains_key("claims"));
    assert_eq!(proj.omitted, vec!["meta_tail".to_owned()]);

    // --with-meta-fields still rebuilds meta_fields cleanly even when default get omits claims.
    let Outcome::Entry(wmf) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            with_meta_fields: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(!wmf.fields.contains_key("claims"));
    let mf = wmf.meta_fields.unwrap();
    assert_eq!(mf["claims"][0]["outcome"], json!("verified"));

    // Conflicting --no-fields + --fields fails with INVALID_ARGUMENT.
    let err = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include_fields: false,
            fields: vec!["status".into()],
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::InvalidArgument);
}

#[test]
fn orient_omits_detail_fields_unless_listed_in_profile_fields() {
    let (_tmp, kb_dir, cache_dir) = seed_kb();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    // Default single-arg orient omits claims, sources, updates and logs them in left_out.
    let Outcome::Orient(single) = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("ev-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let sf = single.focal_entry.unwrap();
    assert!(!sf.fields.contains_key("claims"));
    assert!(!sf.fields.contains_key("sources"));
    assert!(!sf.fields.contains_key("updates"));
    assert!(single
        .left_out
        .iter()
        .any(|l| l.reason.contains("detail field 'claims'")));
    assert!(single
        .left_out
        .iter()
        .any(|l| l.reason.contains("detail field 'sources'")));

    // Profile without fields omits detail fields.
    let Outcome::Orient(brief) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("default_brief".into()),
            id: Some("ev-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let bf = brief.focal_entry.unwrap();
    assert!(!bf.fields.contains_key("claims"));
    assert!(!bf.fields.contains_key("sources"));
    assert!(brief
        .left_out
        .iter()
        .any(|l| l.reason.contains("detail field 'claims'")));

    // Profile listing fields: [claims, sources] keeps those and only omits updates.
    let Outcome::Orient(fc) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("fact_check".into()),
            id: Some("ev-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let ff = fc.focal_entry.unwrap();
    assert!(ff.fields.contains_key("claims"));
    assert!(ff.fields.contains_key("sources"));
    assert!(!ff.fields.contains_key("updates"));
    assert!(!fc
        .left_out
        .iter()
        .any(|l| l.reason.contains("detail field 'claims'")));
    assert!(fc
        .left_out
        .iter()
        .any(|l| l.reason.contains("detail field 'updates'")));
}

#[test]
fn standalone_claims_joins_meta_and_filters() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated_kb();

    // Full claims list joined with active .kb/meta/ verification state.
    let Outcome::Claims(all) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(all.total_claims, 3);
    assert_eq!(all.matched_claims, 3);
    assert_eq!(all.claims[0].id.as_deref(), Some("c1"));
    assert_eq!(all.claims[0].claim_type.as_deref(), Some("amount"));
    assert_eq!(
        all.claims[0].verification.outcome.as_deref(),
        Some("verified")
    );
    assert_eq!(all.claims[0].verification.read.as_deref(), Some("fetched"));
    assert_eq!(
        all.claims[0].verification.verifier.as_deref(),
        Some("auditor-a")
    );
    assert!(!all.claims[0].verification.stale);
    assert!(all.claims[0].verification.record_id.is_some());

    assert_eq!(all.claims[2].id.as_deref(), Some("c3"));
    assert_eq!(all.claims[2].verification.outcome, None);
    assert_eq!(all.claims[2].verification.read, None);
    assert!(!all.claims[2].verification.stale);

    // Filter by outcome, read, and claim_type.
    let Outcome::Claims(verified_amounts) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            outcome: Some("verified".into()),
            read: Some("fetched".into()),
            claim_type: Some("amount".into()),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(verified_amounts.total_claims, 3);
    assert_eq!(verified_amounts.matched_claims, 1);
    assert_eq!(verified_amounts.claims[0].id.as_deref(), Some("c1"));

    let Outcome::Claims(unverified) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            outcome: Some("unverified".into()),
            read: Some("unread".into()),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(unverified.matched_claims, 1);
    assert_eq!(unverified.claims[0].id.as_deref(), Some("c3"));
}

#[test]
fn standalone_claims_detects_staleness_and_handles_empty_entry() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated_kb();

    // Mutate c1's value via patch so its .kb/meta/ record becomes stale.
    eng.execute(Request::Patch(PatchRequest {
        id: "ev-1".into(),
        ops: vec![PatchOp::Set {
            field: "claims".into(),
            value: json!([
                {
                    "id": "c1",
                    "type": "amount",
                    "value": "Obligated $14M in Q3 2026 (revised)",
                    "url": "https://example.gov/filing-1"
                },
                {
                    "id": "c2",
                    "type": "date",
                    "value": "Signed on 2026-07-15",
                    "url": "https://example.gov/filing-2"
                },
                {
                    "id": "c3",
                    "type": "amount",
                    "value": "Reserve balance of $2.5M",
                    "url": "https://example.gov/filing-3"
                }
            ]),
        }],
        ..PatchRequest::default()
    }))
    .unwrap();

    let Outcome::Claims(stale_only) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            outcome: Some("stale".into()),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(stale_only.matched_claims, 1);
    assert_eq!(stale_only.claims[0].id.as_deref(), Some("c1"));
    assert!(stale_only.claims[0].verification.stale);

    // Entry with no claims returns 0 cleanly.
    let Outcome::Claims(empty) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-plain".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(empty.total_claims, 0);
    assert_eq!(empty.matched_claims, 0);
    assert!(empty.claims.is_empty());
}
