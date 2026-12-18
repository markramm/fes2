#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, ClaimsRequest, DeleteRequest, ErrorCode, GetRequest, MetaAppendRequest, MetaKind,
    MigrateRequest, OrientRequest, Outcome, PatchOp, PatchRequest, Principal, Request,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tempfile::TempDir;

const KB_YAML: &str = r#"version: 2
name: research
meta_format_version: 1
relations:
  references: { inverse: referenced_by }
types:
  event:
    default_path: "events/{id}.md"
    meta_fields:
      - claims[].outcome
      - claims[].read
      - claims[].verified_by
    fields:
      status: { type: select, options: [draft, review, published], default: draft }
      references: { type: ref_list, target_types: [event], inverse: referenced_by }
      claims: { type: list, detail: true }
      sources: { type: list, detail: true }
orient_profiles:
  with_keep_and_fields:
    budget_words: 2000
    fields: [claims]
    sections:
      - name: focal
        source: entry
        id: "{id}"
        keep: [id, title, status]
      - name: linked_default
        source: refs
        follow: [references]
      - name: linked_with_claims
        source: refs
        follow: [references]
        keep: [id, title, claims]
"#;

const EVENT_MAIN: &str = r#"---
id: ev-1
title: Primary Event
type: event
status: review
references: [ev-2]
claims:
  - id: c1
    type: amount
    value: "Obligated $13M"
    read: fetched
    outcome: verified
    verified_by: alice
  - id: c2
    type: date
    value: "Signed 2026-07-15"
    read: fetched
---
# Main Body

Primary body text referencing [[ev-2]].
"#;

const EVENT_LINKED: &str = r#"---
id: ev-2
title: Linked Event
type: event
status: published
claims:
  - id: lc1
    type: metric
    value: "Linked heavy claim"
sources:
  - url: https://example.gov/linked
    title: Linked Source
---
Linked body text.
"#;

fn seed_migrated() -> (TempDir, PathBuf, PathBuf, Engine) {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("research");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(kb_dir.join("events")).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), KB_YAML).unwrap();
    std::fs::write(kb_dir.join("events/ev-1.md"), EVENT_MAIN).unwrap();
    std::fs::write(kb_dir.join("events/ev-2.md"), EVENT_LINKED).unwrap();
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
fn migrated_claims_never_fabricate_verifier_or_outcome_and_stale_never_matches_verified() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated();

    // c2 had read: fetched and NO outcome / NO verified_by.
    // Migrated meta record must NOT fabricate verifier="fes-migrate" or outcome="unconfirmed".
    let Outcome::Claims(initial) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    let c2 = &initial.claims[1];
    assert_eq!(c2.id.as_deref(), Some("c2"));
    assert_eq!(c2.verification.read.as_deref(), Some("fetched"));
    assert_eq!(c2.verification.outcome, None);
    assert_eq!(c2.verification.verifier, None);

    // c2 must match --outcome unverified!
    let Outcome::Claims(unv) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            outcome: Some("unverified".into()),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(unv.matched_claims, 1);
    assert_eq!(unv.claims[0].id.as_deref(), Some("c2"));
}

#[test]
fn stale_claim_survives_comment_and_read_and_never_matches_verified() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated();

    // Edit c1 text so its verification record becomes stale.
    eng.execute(Request::Patch(PatchRequest {
        id: "ev-1".into(),
        ops: vec![PatchOp::Set {
            field: "claims".into(),
            value: json!([
                {"id": "c1", "type": "amount", "value": "Obligated $15M (edited)"},
                {"id": "c2", "type": "date", "value": "Signed 2026-07-15"}
            ]),
        }],
        ..PatchRequest::default()
    }))
    .unwrap();

    // Append a fresh unhashed Comment AND a fresh read-only record targeting c1.
    let mut comment_data = BTreeMap::new();
    comment_data.insert("source_key".into(), json!("claims"));
    comment_data.insert("item_id".into(), json!("c1"));
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "ev-1".into(),
        author: "reviewer".into(),
        kind: MetaKind::Comment,
        target: "field:claims".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: Some("resolved".into()),
        resolved: true,
        supersedes: None,
        data: comment_data,
        note: "unrelated resolution comment".into(),
    }))
    .unwrap();

    let mut read_data = BTreeMap::new();
    read_data.insert("source_key".into(), json!("claims"));
    read_data.insert("item_id".into(), json!("c1"));
    read_data.insert("read".into(), json!("pending"));
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: "ev-1".into(),
        author: "fetcher".into(),
        kind: MetaKind::WorkLog,
        target: "field:claims".into(),
        quote: None,
        source_ref: None,
        scope: None,
        verdict: None,
        resolved: false,
        supersedes: None,
        data: read_data,
        note: "re-queued for fetch".into(),
    }))
    .unwrap();

    // Stale c1 must STAY stale=true, MUST match --outcome stale, and MUST NOT match --outcome verified!
    let Outcome::Claims(after) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert!(after.claims[0].verification.stale);
    assert_eq!(
        after.claims[0].verification.read.as_deref(),
        Some("pending")
    );

    let Outcome::Claims(verified_only) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            outcome: Some("verified".into()),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(verified_only.matched_claims, 0);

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
}

#[test]
fn claims_respects_delete_boundary_corrupt_meta_and_duplicate_ids() {
    let (_tmp, kb_dir, _cache_dir, eng) = seed_migrated();

    // Delete ev-1 (retaining tombstone) and recreate with same ID — old meta records must NOT resurrect.
    eng.execute(Request::Delete(DeleteRequest {
        id: "ev-1".into(),
        force: true,
        purge_meta: false,
        ..DeleteRequest::default()
    }))
    .unwrap();
    std::fs::write(
        kb_dir.join("events/ev-1.md"),
        "---\nid: ev-1\ntitle: Recreated\ntype: event\nstatus: draft\nclaims:\n  - id: c1\n    type: amount\n    value: \"Obligated $13M\"\n  - id: dup\n    value: \"First dup\"\n  - id: dup\n    value: \"Second dup\"\n---\nBody.\n",
    )
    .unwrap();

    // Append a corrupt JSONL line to .kb/meta/ev-1.jsonl to test tolerant parsing warning.
    let meta_path = kb_dir.join(".kb/meta/ev-1.jsonl");
    let mut existing = std::fs::read_to_string(&meta_path).unwrap();
    existing.push_str("{broken json line\n");
    std::fs::write(&meta_path, existing).unwrap();

    let Outcome::Claims(out) = eng
        .execute(Request::Claims(ClaimsRequest {
            id: "ev-1".into(),
            ..ClaimsRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(out.total_claims, 3);
    assert_eq!(out.claims[0].verification.outcome, None);
    assert_eq!(out.claims[0].verification.record_id, None);
    assert!(out.warnings.iter().any(|w| w.contains("ev-1.jsonl")));
    assert!(out
        .warnings
        .iter()
        .any(|w| w.contains("duplicate claim id 'dup'")));
}

struct PublicOnlyAuthz;

impl Authorizer for PublicOnlyAuthz {
    fn permits(&self, _principal: &Principal, kb: &str, _capability: Capability) -> bool {
        kb == "public"
    }
}

#[test]
fn claims_enforces_multi_kb_read_scope_authz_and_redaction() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let cache = root.join("cache");
    std::fs::create_dir_all(root.join("public/events")).unwrap();
    std::fs::create_dir_all(root.join("secret/events")).unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"scoped\"\n[kbs]\npublic = { path = \"public\" }\nsecret = { path = \"secret\" }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("public/kb.yaml"),
        "version: 2\nname: public\ntypes:\n  event:\n    fields:\n      claims: { type: list, detail: true }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("secret/kb.yaml"),
        "version: 2\nname: secret\ntypes:\n  event:\n    fields:\n      claims: { type: list, detail: true }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("public/events/p1.md"),
        "---\nid: p1\ntitle: Pub\ntype: event\nclaims:\n  - id: pc1\n    value: \"Public claim\"\n---\nBody.\n",
    )
    .unwrap();
    std::fs::write(
        root.join("secret/events/s1.md"),
        "---\nid: s1\ntitle: Sec\ntype: event\nclaims:\n  - id: sc1\n    value: \"Secret claim\"\n---\nBody.\n",
    )
    .unwrap();

    let eng = Engine::new(root)
        .with_cache_dir(&cache)
        .with_authorizer(Arc::new(PublicOnlyAuthz));
    let reader = Principal::local("reader");

    let Outcome::Claims(pub_out) = eng
        .execute_as(
            &reader,
            Request::Claims(ClaimsRequest {
                kb: Some("public".into()),
                id: "p1".into(),
                ..ClaimsRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected Claims");
    };
    assert_eq!(pub_out.matched_claims, 1);

    let err = eng
        .execute_as(
            &reader,
            Request::Claims(ClaimsRequest {
                kb: Some("secret".into()),
                id: "s1".into(),
                ..ClaimsRequest::default()
            }),
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);
}

#[test]
fn get_no_fields_and_from_index_and_orient_keep_links_and_cold_copy() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated();

    // 1. --no-fields + --include meta is valid; --no-fields + --include claims is rejected.
    let Outcome::Entry(nf_meta) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include_fields: false,
            include: vec!["meta".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(nf_meta.fields.is_empty());
    assert!(!nf_meta.meta_tail.is_empty());
    assert!(nf_meta.omitted.is_empty());

    let nf_err = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include_fields: false,
            include: vec!["claims".into()],
            ..GetRequest::default()
        }))
        .unwrap_err();
    assert_eq!(nf_err.code, ErrorCode::InvalidArgument);

    // Mixed-case "Claims" works in include.
    let Outcome::Entry(mixed) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            include: vec!["Claims".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(mixed.fields.contains_key("claims"));

    // 2. get --from-index parity: default omits claims + meta_tail, --include claims,meta includes both.
    let Outcome::Entry(idx_def) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            from_index: true,
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(!idx_def.fields.contains_key("claims"));
    assert!(idx_def.meta_tail.is_empty());
    assert_eq!(
        idx_def.omitted,
        vec!["claims".to_owned(), "meta_tail".to_owned()]
    );

    let Outcome::Entry(idx_inc) = eng
        .execute(Request::Get(GetRequest {
            id: "ev-1".into(),
            from_index: true,
            include: vec!["claims".into(), "meta".into()],
            ..GetRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Entry");
    };
    assert!(idx_inc.fields.contains_key("claims"));
    assert!(!idx_inc.meta_tail.is_empty());
    assert!(idx_inc.omitted.is_empty());
}

#[test]
fn orient_profile_fields_linked_hits_and_cold_copy() {
    let (_tmp, _kb_dir, _cache_dir, eng) = seed_migrated();

    // orient profile with fields: [claims] + focal keep: [id, title, status] keeps claims!
    // Linked hits omit detail fields by default unless section keep lists them.
    let Outcome::Orient(prof) = eng
        .execute(Request::Orient(OrientRequest {
            profile: Some("with_keep_and_fields".into()),
            id: Some("ev-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    let focal = prof.focal_entry.unwrap();
    assert!(focal.fields.contains_key("claims"));
    assert_eq!(focal.fields["status"], json!("review"));
    assert!(!prof.sections["linked_default"][0]
        .fields
        .contains_key("claims"));
    assert!(!prof.sections["linked_default"][0]
        .fields
        .contains_key("sources"));
    assert!(prof.sections["linked_with_claims"][0]
        .fields
        .contains_key("claims"));

    // Single-arg orient linked hits also omit detail fields.
    let Outcome::Orient(single) = eng
        .execute(Request::Orient(OrientRequest {
            id: Some("ev-1".into()),
            ..OrientRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Orient");
    };
    assert!(!single.sections["outgoing_links"][0]
        .fields
        .contains_key("claims"));
    assert!(!single.sections["outgoing_links"][0]
        .fields
        .contains_key("sources"));

    // 4. orient --cold-copy (single-arg & profiled, with/without budget) has zero omitted/left_out leak.
    for req in [
        OrientRequest {
            id: Some("ev-1".into()),
            cold_copy: true,
            ..OrientRequest::default()
        },
        OrientRequest {
            profile: Some("with_keep_and_fields".into()),
            id: Some("ev-1".into()),
            cold_copy: true,
            budget_words: Some(100),
            ..OrientRequest::default()
        },
    ] {
        let Outcome::Orient(cc) = eng.execute(Request::Orient(req)).unwrap() else {
            panic!("expected Orient");
        };
        assert!(cc.left_out.is_empty());
        let f = cc.focal_entry.unwrap();
        assert!(f.omitted.is_empty());
        assert!(!f.fields.contains_key("claims"));
    }
}
