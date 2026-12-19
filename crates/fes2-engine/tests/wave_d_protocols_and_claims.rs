#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::{Duration, SecondsFormat, Utc};
use fes2_engine::Engine;
use fes2_index::{canonical_index_dump, KbDiskSource, SqliteIndex};
use fes2_model::{
    CreateRequest, ErrorCode, KbSchema, MetaKind, MetaRecord, Outcome, QueryRequest,
    QueueBoardRequest, QueueClaimRequest, QueueReadyRequest, Request, WhereClause,
};
use fes2_patch::encode_meta_jsonl_line;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

const PROTO_KB_YAML: &str = r#"version: 2
name: proto_kb
types:
  event:
    protocols: [temporal, verifiable]
    slots:
      temporal:
        point: happened_on
    fields:
      happened_on: { type: date }
  dossier:
    protocols:
      quantifiable:
        each: claims
        when: { type: figure }
        value: value
        unit: unit
        kind: qualifier
      temporal:
        each: claims
        when: { type: date }
        point: value
    fields:
      claims:
        type: list
        items:
          type: object
          properties:
            id: { type: text }
            type: { type: select, options: [figure, date, quote] }
            value: { type: any }
            unit: { type: text }
            qualifier: { type: text }
"#;

const QUEUE_KB_YAML: &str = r#"version: 2
name: queue_kb
types:
  task:
    protocols:
      claimable:
        state: status
        assignee: assignee
        write_through: true
        claimed_state: in_progress
        release_state: open
        dispatchable_states: [open]
        allow_reclaim_in_progress: true
        board:
          lanes:
            - { name: open, states: [open] }
            - { name: in_progress, states: [in_progress], include_active_leases: true }
            - { name: done, states: [done] }
    state_machine:
      field: status
      initial: open
      settled: [done]
      states: [open, in_progress, done]
    fields:
      status: { type: select, options: [open, in_progress, done], default: open }
      assignee: { type: text }
"#;

fn query_ids(eng: &Engine, expr: &str) -> Vec<String> {
    let Outcome::Query(q) = eng
        .execute(Request::Query(QueryRequest {
            where_clauses: vec![WhereClause::parse_expr(expr).unwrap()],
            limit: 10,
            ..QueryRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected Query");
    };
    q.hits.into_iter().map(|h| h.id).collect()
}

#[test]
fn typed_protocol_bindings_support_adr0056_slots_each_and_serde_roundtrip() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), PROTO_KB_YAML).unwrap();

    let schema = KbSchema::parse_yaml(PROTO_KB_YAML).unwrap();
    fes2_protocols::validate_schema_protocols(&schema).unwrap();
    let event_protos = &schema.types["event"].protocols;
    assert_eq!(
        event_protos
            .temporal
            .as_ref()
            .and_then(|t| t.point.as_deref()),
        Some("happened_on")
    );
    assert!(event_protos.verifiable.is_some());

    let reparsed = KbSchema::parse_yaml(&fes2_model::yaml::to_string(&schema).unwrap()).unwrap();
    assert_eq!(
        reparsed.types["event"]
            .protocols
            .temporal
            .as_ref()
            .unwrap()
            .point
            .as_deref(),
        Some("happened_on")
    );
    assert_eq!(
        reparsed.types["dossier"]
            .protocols
            .quantifiable
            .as_ref()
            .and_then(|q| q.inline.as_ref())
            .and_then(|s| s.each.as_deref()),
        Some("claims")
    );

    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "event".into(),
        id: Some("ev-1".into()),
        title: "Filing Date".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("happened_on".into(), json!("2026-03-10"))]),
        body: "Filed.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "dossier".into(),
        id: Some("dos-1".into()),
        title: "Contract Dossier".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([(
            "claims".into(),
            json!([
                { "id": "c-fig", "type": "figure", "value": 42_000_000, "unit": "USD", "qualifier": "ceiling" },
                { "id": "c-date", "type": "date", "value": "2026-08-15" },
                { "id": "c-quote", "type": "quote", "value": "ignored" }
            ]),
        )]),
        body: "Claims body.".into(),
        dry_run: false,
    }))
    .unwrap();

    assert_eq!(
        query_ids(&eng, "quantifiable.value>=10000000"),
        vec!["dos-1"]
    );
    assert_eq!(query_ids(&eng, "temporal.overlaps=2026-08"), vec!["dos-1"]);
    assert_eq!(query_ids(&eng, "temporal.overlaps=2026-03"), vec!["ev-1"]);
}

fn seed_durable_claim_queue_kb(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    std::fs::write(kb_dir.join("kb.yaml"), QUEUE_KB_YAML).unwrap();
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    for (id, status, assignee) in [
        ("t-open", "open", None),
        ("t-active", "open", None),
        ("t-expired", "in_progress", Some("worker-old")),
        ("t-reborn", "in_progress", Some("worker-ghost")),
    ] {
        let mut fields = BTreeMap::from([("status".into(), json!(status))]);
        if let Some(a) = assignee {
            fields.insert("assignee".into(), json!(a));
        }
        eng.execute(Request::Create(CreateRequest {
            kb: None,
            entry_type: "task".into(),
            id: Some(id.into()),
            title: format!("Task {id}"),
            summary: None,
            tags: Vec::new(),
            fields,
            body: "Work item.".into(),
            dry_run: false,
        }))
        .unwrap();
    }
    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-active".into(),
        worker_id: "worker-a".into(),
        run_id: Some("run-1".into()),
        ttl_secs: Some(3600),
        durable: true,
    }))
    .unwrap();
    write_expired_and_delete_boundary_ledgers(&kb_dir.join(".kb/meta"));
    eng
}

fn write_expired_and_delete_boundary_ledgers(meta_dir: &Path) {
    std::fs::create_dir_all(meta_dir).unwrap();
    let expired_ts =
        (Utc::now() - Duration::seconds(120)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut exp_rec = MetaRecord::simple(
        "m-exp".into(),
        Utc::now() - Duration::seconds(200),
        "worker-old".into(),
        MetaKind::WorkLog,
        "expired claim".into(),
    );
    exp_rec.data.insert(
        "durable_claim".into(),
        json!({ "action": "claimed", "worker_id": "worker-old", "expires_at": expired_ts }),
    );
    let mut exp_bytes = b"\xffnot-valid-utf8\n".to_vec();
    exp_bytes.extend_from_slice(encode_meta_jsonl_line(&exp_rec).unwrap().as_bytes());
    std::fs::write(meta_dir.join("t-expired.jsonl"), exp_bytes).unwrap();

    let future_ts =
        (Utc::now() + Duration::seconds(3600)).to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut pre_del = MetaRecord::simple(
        "m-pre".into(),
        Utc::now() - Duration::seconds(50),
        "worker-ghost".into(),
        MetaKind::WorkLog,
        "old claim".into(),
    );
    pre_del.data.insert(
        "durable_claim".into(),
        json!({ "action": "claimed", "worker_id": "worker-ghost", "expires_at": future_ts }),
    );
    let mut del_rec = MetaRecord::simple(
        "m-del".into(),
        Utc::now() - Duration::seconds(10),
        "admin".into(),
        MetaKind::WorkLog,
        "deleted".into(),
    );
    del_rec.verdict = Some("deleted".into());
    let reborn_buf = format!(
        "{}{}",
        encode_meta_jsonl_line(&pre_del).unwrap(),
        encode_meta_jsonl_line(&del_rec).unwrap()
    );
    std::fs::write(meta_dir.join("t-reborn.jsonl"), reborn_buf).unwrap();
}

#[test]
fn queue_ready_and_board_read_durable_claims_from_sqlite_with_delete_boundary_and_rebuild_parity() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    let eng = seed_durable_claim_queue_kb(&kb_dir, &cache_dir);

    let schema = KbSchema::parse_yaml(QUEUE_KB_YAML).unwrap();
    let mut fresh = SqliteIndex::open_in_memory().unwrap();
    fresh
        .sync_kb(&KbDiskSource {
            kb_name: "queue_kb",
            root_dir: &kb_dir,
            schema: &schema,
            schema_raw: QUEUE_KB_YAML,
        })
        .unwrap();
    let active_proj = fresh
        .get_durable_claim("queue_kb", "t-active")
        .unwrap()
        .unwrap();
    assert_eq!(active_proj.worker_id.as_deref(), Some("worker-a"));
    assert_eq!(active_proj.run_id.as_deref(), Some("run-1"));
    assert!(fresh
        .get_durable_claim("queue_kb", "t-reborn")
        .unwrap()
        .is_none());

    let Outcome::QueueReady(ready) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 20,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    let ready_ids: Vec<&str> = ready.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ready_ids.contains(&"t-open") && ready_ids.contains(&"t-expired"));
    assert!(!ready_ids.contains(&"t-active"));

    let db_path = std::fs::read_dir(&cache_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("db")
                && p.file_name().and_then(|n| n.to_str()) != Some("leases.db")
        })
        .unwrap();
    let eng_idx = SqliteIndex::open_read_only(&db_path).unwrap();
    assert_eq!(
        canonical_index_dump(&eng_idx).unwrap(),
        canonical_index_dump(&fresh).unwrap()
    );

    // Delete .kb/meta/ entirely on disk while reading from the synced read-only session:
    // proves queue ready & board read durable claims 100% from SQLite idx_durable_claim.
    std::fs::remove_dir_all(kb_dir.join(".kb/meta")).unwrap();
    let ro_session = eng.open_read_session().unwrap();
    let Outcome::QueueReady(ro_ready) = ro_session
        .execute(Request::QueueReady(QueueReadyRequest {
            limit: 20,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    let ro_ids: Vec<&str> = ro_ready.items.iter().map(|i| i.id.as_str()).collect();
    assert!(ro_ids.contains(&"t-open") && ro_ids.contains(&"t-expired"));
    assert!(!ro_ids.contains(&"t-active"));

    let Outcome::QueueBoard(ro_board) = ro_session
        .execute(Request::QueueBoard(QueueBoardRequest {
            limit: Some(20),
            ..QueueBoardRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    assert!(ro_board.lanes["in_progress"]
        .iter()
        .any(|i| i.id == "t-active"));
}

#[test]
fn protocol_bindings_slotless_defaults_slots_validation_and_json_roundtrip() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let cache_dir = tmp.path().join("cache");
    std::fs::create_dir_all(&kb_dir).unwrap();
    let slotless_yaml = r#"version: 2
name: slotless_kb
types:
  event:
    protocols: [temporal]
    fields:
      date: { type: date }
  link_item:
    protocols:
      connective:
        relation: refs
        from: src
        to: dst
        custom_conn: keep-me
      synthesizing:
        spokes: items
        custom_synth: keep-synth
      quantifiable:
        custom_quant: keep-quant
        entries:
          - { value: score, unit: PTS }
    fields:
      src: { type: ref }
      dst: { type: ref }
      items: { type: ref_list }
      score: { type: number }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), slotless_yaml).unwrap();
    let schema = KbSchema::parse_yaml(slotless_yaml).unwrap();
    fes2_protocols::validate_schema_protocols(&schema).unwrap();

    // JSON round-trip preserves ProtocolBindings and extra keys cleanly.
    let json_str = serde_json::to_string(&schema).unwrap();
    let from_json: KbSchema = serde_json::from_str(&json_str).unwrap();
    assert_eq!(
        from_json.types["event"].protocols,
        schema.types["event"].protocols
    );
    assert_eq!(
        from_json.types["link_item"]
            .protocols
            .connective
            .as_ref()
            .unwrap()
            .extra
            .get("custom_conn"),
        Some(&serde_json::Value::String("keep-me".into()))
    );
    assert_eq!(
        from_json.types["link_item"]
            .protocols
            .synthesizing
            .as_ref()
            .unwrap()
            .extra
            .get("custom_synth"),
        Some(&serde_json::Value::String("keep-synth".into()))
    );
    assert_eq!(
        from_json.types["link_item"]
            .protocols
            .quantifiable
            .as_ref()
            .unwrap()
            .extra
            .get("custom_quant"),
        Some(&serde_json::Value::String("keep-quant".into()))
    );

    // Slot-less `protocols: [temporal]` projects default `date` and passes `--where temporal.*`.
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache_dir);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "event".into(),
        id: Some("ev-default".into()),
        title: "Default Temporal".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([("date".into(), json!("2026-05-12"))]),
        body: "Happened.".into(),
        dry_run: false,
    }))
    .unwrap();
    assert_eq!(
        query_ids(&eng, "temporal.overlaps=2026-05"),
        vec!["ev-default"]
    );
}

#[test]
fn protocol_bindings_rejects_ambiguous_or_unknown_slots_and_shape_mismatches() {
    // Reject ambiguous multi-protocol flat slots, unknown flat slots, and non-mapping slots.
    let ambig = "version: 2\nname: x\ntypes:\n  a:\n    protocols: [temporal, quantifiable]\n    slots: { point: d, each: items, value: v }\n    fields: { d: { type: date }, items: { type: list } }\n";
    assert!(KbSchema::parse_yaml(ambig)
        .unwrap_err()
        .message
        .contains("ambiguous"));
    let unknown_slot = "version: 2\nname: x\ntypes:\n  a:\n    protocols: [temporal, quantifiable]\n    slots: { ponit: d }\n    fields: { d: { type: date } }\n";
    assert!(KbSchema::parse_yaml(unknown_slot)
        .unwrap_err()
        .message
        .contains("unknown key 'ponit'"));
    let non_map = "version: 2\nname: x\ntypes:\n  a:\n    protocols: [temporal]\n    slots: [point]\n    fields: { d: { type: date } }\n";
    assert!(KbSchema::parse_yaml(non_map)
        .unwrap_err()
        .message
        .contains("slots must be a mapping"));

    // Unknown protocol attaches did_you_mean; shape mismatches rejected.
    let bad_proto = KbSchema::parse_yaml(
        "version: 2\nname: x\ntypes:\n  a:\n    protocols: { temporl: true }\n",
    )
    .unwrap();
    let perr = fes2_protocols::validate_schema_protocols(&bad_proto).unwrap_err();
    assert_eq!(perr.code, ErrorCode::SchemaMismatch);
    assert!(perr.did_you_mean().iter().any(|s| s == "temporal"));

    let bad_each = KbSchema::parse_yaml(
        "version: 2\nname: x\ntypes:\n  a:\n    protocols: { temporal: { each: note, point: d } }\n    fields: { note: { type: text } }\n",
    )
    .unwrap();
    assert_eq!(
        fes2_protocols::validate_schema_protocols(&bad_each)
            .unwrap_err()
            .code,
        ErrorCode::SchemaMismatch
    );
    let bad_scalar = KbSchema::parse_yaml(
        "version: 2\nname: x\ntypes:\n  a:\n    protocols: { temporal: { point: dates } }\n    fields: { dates: { type: list } }\n",
    )
    .unwrap();
    assert_eq!(
        fes2_protocols::validate_schema_protocols(&bad_scalar)
            .unwrap_err()
            .code,
        ErrorCode::SchemaMismatch
    );
}
