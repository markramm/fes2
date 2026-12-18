#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::Utc;
use fes2_engine::Engine;
use fes2_model::{
    CreateRequest, ErrorCode, MetaAppendRequest, MetaKind, MetaListRequest, MetaRecord, Outcome,
    PatchOp, PatchRequest, QueryRequest, Request, VerificationStatus, WhereClause,
};
use fes2_patch::{compute_blake3_hex, encode_meta_jsonl_line};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use tempfile::TempDir;

fn append_legacy_blake3_field_verif(kb_dir: &Path, id: &str, field: &str, legacy_canonical: &str) {
    let legacy_hash = compute_blake3_hex(legacy_canonical.as_bytes());
    let mut rec = MetaRecord::simple(
        "m-legacy-b3".into(),
        Utc::now(),
        "old-auditor".into(),
        MetaKind::Verification,
        "Legacy blake3 verification".into(),
    );
    rec.target = format!("field:{field}");
    rec.value_hash = Some(legacy_hash);
    rec.source_ref = Some("https://example.org/legacy".into());
    rec.verdict = Some("verified".into());
    let meta_path = kb_dir.join(format!(".kb/meta/{id}.jsonl"));
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&meta_path)
        .unwrap();
    f.write_all(encode_meta_jsonl_line(&rec).unwrap().as_bytes())
        .unwrap();
}

fn list_verifications(eng: &Engine, id: &str) -> Vec<fes2_model::MetaRecordWithStatus> {
    let Outcome::Meta(out) = eng
        .execute(Request::MetaList(MetaListRequest {
            kb: None,
            id: id.into(),
            kind: Some(MetaKind::Verification),
            stale_only: false,
        }))
        .unwrap()
    else {
        panic!("expected MetaList");
    };
    out.records
}

#[test]
fn jcs_field_hash_writes_sha256_and_preserves_legacy_blake3_verification() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let kb_yaml = "version: 2\nname: jcs_kb\ntypes:\n  record:\n    fields:\n      payload: { type: object }\n      legacy_payload: { type: object }\n";
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);

    let payload = json!({ "\u{fb33}": "after", "\u{1f600}": "before", "amount": 1.0 });
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "record".into(),
        id: Some("rec-1".into()),
        title: "JCS Field Record".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            ("payload".into(), payload.clone()),
            ("legacy_payload".into(), payload.clone()),
        ]),
        body: "Body text.".into(),
        dry_run: false,
    }))
    .unwrap();

    let Outcome::Meta(appended) = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "rec-1".into(),
            author: "auditor".into(),
            kind: MetaKind::Verification,
            target: "field:payload".into(),
            quote: None,
            source_ref: Some("https://example.org/source".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note: "JCS verified".into(),
        }))
        .unwrap()
    else {
        panic!("expected Meta outcome");
    };
    let stored_hash = appended.records[0].record.value_hash.clone().unwrap();
    assert!(stored_hash.starts_with("sha256:"), "got {stored_hash}");
    assert_eq!(
        stored_hash,
        fes2_model::jcs::canonical_json_sha256(&payload).unwrap()
    );

    let legacy_canonical = "{\"amount\":1.0,\"\u{fb33}\":\"after\",\"\u{1f600}\":\"before\"}";
    append_legacy_blake3_field_verif(&kb_dir, "rec-1", "legacy_payload", legacy_canonical);

    let listed = list_verifications(&eng, "rec-1");
    assert_eq!(listed.len(), 2);
    assert!(listed
        .iter()
        .all(|item| item.verification_status == Some(VerificationStatus::Fresh)));

    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "rec-1".into(),
        ops: vec![
            PatchOp::Set {
                field: "payload".into(),
                value: json!({ "amount": 2.0 }),
            },
            PatchOp::Set {
                field: "legacy_payload".into(),
                value: json!({ "amount": 2.0 }),
            },
        ],
        ..PatchRequest::default()
    }))
    .unwrap();

    let after = list_verifications(&eng, "rec-1");
    assert_eq!(after.len(), 2);
    assert!(after.iter().all(|item| matches!(
        item.verification_status,
        Some(VerificationStatus::Stale { .. })
    )));
}

fn seed_nested_object_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    let kb_yaml = r#"version: 2
name: nested_kb
types:
  packet:
    fields:
      schedule:
        type: object
        properties:
          due_date: { type: date }
          priority_tier: { type: number }
          meta:
            type: object
            properties:
              owner: { type: text }
      review:
        type: object
        properties:
          tags: { type: list, items: { type: text } }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    for (id, due, tier, owner, rtags) in [
        ("p-early", "2026-02-01", 1, "alice", vec!["security", "api"]),
        ("p-mid", "2026-06-15", 3, "bob", vec!["perf"]),
        ("p-late", "2026-11-20", 2, "alice", vec!["security"]),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "packet".into(),
            id: Some(id.into()),
            title: format!("Packet {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([
                (
                    "schedule".into(),
                    json!({
                        "due_date": due,
                        "priority_tier": tier,
                        "meta": { "owner": owner }
                    }),
                ),
                ("review".into(), json!({ "tags": rtags })),
            ]),
            body: "Packet body.".into(),
            dry_run: false,
        }))
        .unwrap();
    }
    eng
}

fn run_query(eng: &Engine, req: QueryRequest) -> fes2_model::QueryOutcome {
    let Outcome::Query(q) = eng.execute(Request::Query(req)).unwrap() else {
        panic!("expected Query");
    };
    *q
}

#[test]
fn declared_nested_object_paths_support_where_sort_group_by_and_validation() {
    let tmp = TempDir::new().unwrap();
    let eng = seed_nested_object_kb(&tmp.path().join("kb"), &tmp.path().join("cache"));

    let q_due = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("schedule.due_date>=2026-06-01").unwrap()],
            sort: Some("schedule.due_date:asc".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let ids: Vec<&str> = q_due.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(ids, vec!["p-mid", "p-late"]);

    let q_num = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("schedule.priority_tier>=2").unwrap()],
            sort: Some("-schedule.priority_tier".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let num_ids: Vec<&str> = q_num.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(num_ids, vec!["p-mid", "p-late"]);

    let bad_num = eng
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("schedule.priority_tier>=high").unwrap()],
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(bad_num.code, ErrorCode::InvalidArgument);
    assert!(bad_num.message.contains("numeric field"));

    let q_list = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![
                WhereClause::parse_expr("review.tags=security").unwrap(),
                WhereClause::parse_expr("schedule.meta.owner=alice").unwrap(),
            ],
            group_by: Some("schedule.meta.owner".into()),
            sort: Some("id:asc".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let list_ids: Vec<&str> = q_list.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(list_ids, vec!["p-early", "p-late"]);
    assert_eq!(q_list.facets["schedule.meta.owner"][0].value, "alice");
    assert_eq!(q_list.facets["schedule.meta.owner"][0].count, 2);

    let unknown_err = eng
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("schedule.due_dat=2026-01-01").unwrap()],
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(unknown_err.code, ErrorCode::InvalidArgument);
    assert!(unknown_err
        .did_you_mean()
        .iter()
        .any(|s| s == "schedule.due_date"));

    let bad_group = eng
        .execute(Request::Query(QueryRequest {
            group_by: Some("schedule.due_dat".into()),
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap_err();
    assert_eq!(bad_group.code, ErrorCode::InvalidArgument);
    assert!(bad_group.message.contains("unknown group_by field"));
    assert!(bad_group
        .did_you_mean()
        .iter()
        .any(|s| s == "schedule.due_date"));
}

fn seed_multi_kb_nested_objects(root: &Path, cache_dir: &Path) -> Engine {
    let kb_a = root.join("alpha");
    let kb_b = root.join("beta");
    std::fs::create_dir_all(&kb_a).unwrap();
    std::fs::create_dir_all(&kb_b).unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"multi\"\n[kbs]\nalpha = \"alpha\"\nbeta = \"beta\"\n",
    )
    .unwrap();
    let alpha_yaml = r#"version: 2
name: alpha
types:
  item:
    fields:
      schedule:
        type: object
        properties:
          due_date: { type: date }
      financial:
        type: object
        properties:
          budget: { type: number }
      verification:
        type: object
        properties:
          reviewer: { type: text }
          levels: { type: list, items: { type: number } }
      graph:
        type: object
        properties:
          layout: { type: text }
"#;
    std::fs::write(kb_a.join("kb.yaml"), alpha_yaml).unwrap();
    std::fs::write(
        kb_b.join("plain.md"),
        "---\nid: b-1\ntitle: Plain Note\n---\nBody.\n",
    )
    .unwrap();

    let eng = Engine::new(root).with_cache_dir(cache_dir);
    for (id, due, budget, rev, levels, layout) in [
        ("a-1", "2026-02-01", 300, "alice", vec![1, 2], "radial"),
        ("a-2", "2026-06-15", 900, "bob", vec![2, 3], "tree"),
        ("a-3", "2026-11-01", 600, "alice", vec![4], "radial"),
    ] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some("alpha".into()),
            entry_type: "item".into(),
            id: Some(id.into()),
            title: format!("Item {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([
                ("schedule".into(), json!({ "due_date": due })),
                ("financial".into(), json!({ "budget": budget })),
                (
                    "verification".into(),
                    json!({ "reviewer": rev, "levels": levels }),
                ),
                ("graph".into(), json!({ "layout": layout })),
            ]),
            body: "Body.".into(),
            dry_run: false,
        }))
        .unwrap();
    }
    eng
}

#[test]
fn multi_kb_schemaless_in_list_and_protocol_named_nested_object_roots() {
    let tmp = TempDir::new().unwrap();
    let eng = seed_multi_kb_nested_objects(&tmp.path().join("lib"), &tmp.path().join("cache"));

    // Multi-KB partial scope note + IN list on nested dotted field.
    let q_multi = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr(
                "schedule.due_date IN (2026-02-01,2026-06-15)",
            )
            .unwrap()],
            sort: Some("id:asc".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let multi_ids: Vec<&str> = q_multi.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(multi_ids, vec!["a-1", "a-2"]);
    assert!(q_multi
        .filters_dropped
        .iter()
        .any(|n| n.contains("schedule.due_date") && n.contains("beta")));

    // Protocol-named object roots across --where, --sort, --group-by, and numeric nested list.
    let q_proto_roots = run_query(
        &eng,
        QueryRequest {
            kbs: vec!["alpha".into()],
            where_clauses: vec![
                WhereClause::parse_expr("financial.budget>=300").unwrap(),
                WhereClause::parse_expr("graph.layout=radial").unwrap(),
            ],
            sort: Some("-financial.budget".into()),
            group_by: Some("verification.reviewer".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let root_ids: Vec<&str> = q_proto_roots.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(root_ids, vec!["a-3", "a-1"]);
    assert_eq!(
        q_proto_roots.facets["verification.reviewer"][0].value,
        "alice"
    );
    assert_eq!(q_proto_roots.facets["verification.reviewer"][0].count, 2);

    let q_num_list = run_query(
        &eng,
        QueryRequest {
            kbs: vec!["alpha".into()],
            where_clauses: vec![WhereClause::parse_expr("verification.levels=2").unwrap()],
            sort: Some("id:asc".into()),
            limit: 10,
            ..QueryRequest::default()
        },
    );
    let num_list_ids: Vec<&str> = q_num_list.hits.iter().map(|h| h.id.as_str()).collect();
    assert_eq!(num_list_ids, vec!["a-1", "a-2"]);
}

#[test]
fn literal_dotted_top_level_key_wins_over_nested_object_property_without_pk_abort() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let yaml = r#"version: 2
name: citykb
types:
  place:
    fields:
      address:
        type: object
        properties:
          city: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
    std::fs::write(
        kb_dir.join("p-1.md"),
        "---\nid: p-1\ntitle: Dual City\ntype: place\naddress:\n  city: Paris\n\"address.city\": London\n---\nBody.\n",
    )
    .unwrap();
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    // Must sync cleanly without SQLite PK collision and let the literal top-level key win.
    let q_london = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("address.city=London").unwrap()],
            limit: 10,
            ..QueryRequest::default()
        },
    );
    assert_eq!(q_london.hits.len(), 1);
    assert_eq!(q_london.hits[0].id, "p-1");

    let q_paris = run_query(
        &eng,
        QueryRequest {
            where_clauses: vec![WhereClause::parse_expr("address.city=Paris").unwrap()],
            limit: 10,
            ..QueryRequest::default()
        },
    );
    assert!(q_paris.hits.is_empty());

    // Field anchor verification must agree with the literal top-level key ("London").
    let out = eng
        .execute(Request::MetaAppend(MetaAppendRequest {
            kb: None,
            id: "p-1".into(),
            author: "auditor".into(),
            kind: MetaKind::Verification,
            target: "field:address.city".into(),
            quote: None,
            source_ref: Some("https://example.org/city-registry".into()),
            scope: None,
            verdict: Some("verified".into()),
            resolved: false,
            supersedes: None,
            data: BTreeMap::from([("source_tier".into(), json!("1A"))]),
            note: "Confirmed literal address.city=London".into(),
        }))
        .unwrap();
    let Outcome::Meta(meta) = out else {
        panic!("expected Outcome::Meta");
    };
    assert_eq!(meta.epistemic.state, fes2_model::EpistemicState::Verified);
    assert_eq!(
        meta.records[0].record.value_hash.as_deref(),
        Some(
            fes2_model::jcs::canonical_json_sha256(&json!("London"))
                .unwrap()
                .as_str()
        )
    );
}
