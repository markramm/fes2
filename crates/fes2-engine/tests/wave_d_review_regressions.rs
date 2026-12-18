#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use chrono::Utc;
use fes2_engine::{Authorizer, Engine};
use fes2_index::SqliteIndex;
use fes2_model::{
    Capability, CreateRequest, MetaAppendRequest, MetaKind, MetaListRequest, MetaRecord,
    MetaStaleDiffRequest, Outcome, PatchOp, PatchRequest, Principal, QueueBoardRequest,
    QueueClaimRequest, QueueHeartbeatRequest, QueueReadyRequest, QueueReleaseRequest, Request,
    VerificationStatus,
};
use fes2_patch::{compute_blake3_hex, encode_meta_jsonl_line};
use serde_json::json;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use tempfile::TempDir;

struct KbAOnlyAuthorizer;
impl Authorizer for KbAOnlyAuthorizer {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        match principal.actor.as_str() {
            "reader-a" => kb == "kb_a" && matches!(cap, Capability::Read),
            _ => true,
        }
    }
}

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

fn append_verif(
    eng: &Engine,
    id: &str,
    target: &str,
    source_ref: &str,
    data: BTreeMap<String, serde_json::Value>,
) {
    eng.execute(Request::MetaAppend(MetaAppendRequest {
        kb: None,
        id: id.into(),
        author: "auditor".into(),
        kind: MetaKind::Verification,
        target: target.into(),
        quote: None,
        source_ref: Some(source_ref.into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data,
        note: format!("verified {target}"),
    }))
    .unwrap();
}

fn append_raw_verif(kb_dir: &Path, id: &str, rec_id: &str, target: &str, hash: &str) {
    let mut rec = MetaRecord::simple(
        rec_id.into(),
        Utc::now(),
        "auditor".into(),
        MetaKind::Verification,
        "raw verification".into(),
    );
    rec.target = target.into();
    rec.value_hash = Some(hash.into());
    rec.source_ref = Some("https://audit.example/raw".into());
    rec.verdict = Some("verified".into());
    let mut mf = std::fs::OpenOptions::new()
        .append(true)
        .open(kb_dir.join(format!(".kb/meta/{id}.jsonl")))
        .unwrap();
    mf.write_all(encode_meta_jsonl_line(&rec).unwrap().as_bytes())
        .unwrap();
}

fn seed_sources_dossier(kb_dir: &Path, cache_dir: &Path) -> Engine {
    std::fs::create_dir_all(kb_dir).unwrap();
    let kb_yaml = r#"version: 2
name: src_kb
types:
  dossier:
    fields:
      sources: { type: list }
      claims: { type: list }
      schedule:
        type: object
        properties:
          due_date: { type: date }
      legacy_note: { type: text }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), kb_yaml).unwrap();
    let eng = Engine::new(kb_dir).with_cache_dir(cache_dir);
    eng.execute(Request::Create(CreateRequest {
        kb: None,
        entry_type: "dossier".into(),
        id: Some("d-1".into()),
        title: "Sources & Claims".into(),
        summary: None,
        tags: Vec::new(),
        fields: BTreeMap::from([
            (
                "sources".into(),
                json!([{ "url": "https://primary.example/doc", "title": "Primary" }]),
            ),
            (
                "claims".into(),
                json!([
                    { "id": "c1", "assertion": "A" },
                    { "id": "c2", "assertion": "B" }
                ]),
            ),
            ("schedule".into(), json!({ "due_date": "2026-04-01" })),
            ("legacy_note".into(), json!("v1")),
        ]),
        body: "Body.".into(),
        dry_run: false,
    }))
    .unwrap();
    eng
}

fn mutate_dossier_fields(eng: &Engine) {
    eng.execute(Request::Patch(PatchRequest {
        kb: None,
        id: "d-1".into(),
        ops: vec![
            PatchOp::Set {
                field: "sources".into(),
                value: json!([{ "url": "https://primary.example/doc", "title": "Edited" }]),
            },
            PatchOp::Set {
                field: "claims".into(),
                value: json!([
                    { "id": "c1", "assertion": "A-edited" },
                    { "id": "c2", "assertion": "B" }
                ]),
            },
            PatchOp::Set {
                field: "schedule".into(),
                value: json!({ "due_date": "2026-09-01" }),
            },
            PatchOp::Set {
                field: "legacy_note".into(),
                value: json!("v2"),
            },
        ],
        ..PatchRequest::default()
    }))
    .unwrap();
}

fn list_verifs(eng: &Engine, id: &str) -> Vec<fes2_model::MetaRecordWithStatus> {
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
fn field_sources_item_scoped_dotted_and_legacy_stale_diff_and_unknown_prefix() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("kb");
    let eng = seed_sources_dossier(&kb_dir, &tmp.path().join("cache"));

    // 1) Whole-field field:sources with an external URL not in sources[] is Fresh at t=0.
    append_verif(
        &eng,
        "d-1",
        "field:sources",
        "https://audit.example/ext",
        BTreeMap::new(),
    );
    let ext_records = list_verifs(&eng, "d-1");
    assert_eq!(ext_records.len(), 1);
    assert_eq!(
        ext_records[0].verification_status,
        Some(VerificationStatus::Fresh)
    );

    // 2) Whole-field field:sources with a URL present in sources[] supersedes #1 and is Fresh at t=0.
    append_verif(
        &eng,
        "d-1",
        "field:sources",
        "https://primary.example/doc",
        BTreeMap::new(),
    );
    append_verif(
        &eng,
        "d-1",
        "field:claims",
        "https://audit.example/c1",
        BTreeMap::from([("item_id".into(), json!("c1"))]),
    );
    append_verif(
        &eng,
        "d-1",
        "field:schedule.due_date",
        "https://audit.example/due",
        BTreeMap::new(),
    );
    let leg_hash = compute_blake3_hex(b"\"v1\"");
    append_raw_verif(
        &kb_dir,
        "d-1",
        "m-legacy-b3",
        "field:legacy_note",
        &leg_hash,
    );

    let initial = list_verifs(&eng, "d-1");
    assert_eq!(initial.len(), 5);
    assert!(matches!(
        initial[0].verification_status,
        Some(VerificationStatus::Superseded { .. })
    ));
    assert!(initial[1..]
        .iter()
        .all(|r| r.verification_status == Some(VerificationStatus::Fresh)));

    append_raw_verif(&kb_dir, "d-1", "m-md5", "field:title", "md5:deadbeef");
    mutate_dossier_fields(&eng);

    let Outcome::MetaStaleDiff(diff_out) = eng
        .execute(Request::MetaStaleDiff(MetaStaleDiffRequest {
            kb: None,
            id: "d-1".into(),
            record_id: None,
        }))
        .unwrap()
    else {
        panic!("expected MetaStaleDiff");
    };
    assert_eq!(diff_out.stale_count, 5);
    assert!(diff_out
        .diffs
        .iter()
        .any(|d| d.target == "field:sources" && d.diff.unified_diff.is_some()));
    assert!(diff_out
        .diffs
        .iter()
        .any(|d| d.target == "field:schedule.due_date" && d.diff.unified_diff.is_some()));
    assert!(diff_out.diffs.iter().any(|d| d.record_id == "m-legacy-b3"
        && d.diff
            .current_hash
            .as_deref()
            .is_some_and(|h| h.starts_with("blake3:"))));
    assert!(diff_out.diffs.iter().any(|d| d.record_id == "m-md5"));
}

fn seed_two_queue_kbs(root: &Path, cache_dir: &Path) -> Engine {
    let kb_a = root.join("kb_a");
    let kb_b = root.join("kb_b");
    std::fs::create_dir_all(&kb_a).unwrap();
    std::fs::create_dir_all(&kb_b).unwrap();
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"qlib\"\n[kbs]\nkb_a = \"kb_a\"\nkb_b = \"kb_b\"\n",
    )
    .unwrap();
    std::fs::write(
        kb_a.join("kb.yaml"),
        QUEUE_KB_YAML.replace("queue_kb", "kb_a"),
    )
    .unwrap();
    std::fs::write(
        kb_b.join("kb.yaml"),
        QUEUE_KB_YAML.replace("queue_kb", "kb_b"),
    )
    .unwrap();
    let eng = Engine::new(root)
        .with_cache_dir(cache_dir)
        .with_authorizer(Arc::new(KbAOnlyAuthorizer));
    for (kb, id) in [("kb_a", "ta-1"), ("kb_b", "tb-1")] {
        eng.execute(Request::Create(CreateRequest {
            kb: Some(kb.into()),
            entry_type: "task".into(),
            id: Some(id.into()),
            title: format!("Task {id}"),
            summary: None,
            tags: Vec::new(),
            fields: BTreeMap::from([("status".into(), json!("open"))]),
            body: "Work.".into(),
            dry_run: false,
        }))
        .unwrap();
    }
    eng
}

fn find_index_db(cache_dir: &Path) -> std::path::PathBuf {
    std::fs::read_dir(cache_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| {
            p.extension().and_then(|e| e.to_str()) == Some("db")
                && p.file_name().and_then(|n| n.to_str()) != Some("leases.db")
        })
        .unwrap()
}

#[test]
fn same_session_write_through_upgrade_backfill_and_read_scope_isolation() {
    let tmp = TempDir::new().unwrap();
    let cache_dir = tmp.path().join("cache");
    let eng = seed_two_queue_kbs(&tmp.path().join("lib"), &cache_dir);

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: Some("kb_a".into()),
        id: "ta-1".into(),
        worker_id: "w-1".into(),
        run_id: Some("r-1".into()),
        ttl_secs: Some(600),
        durable: true,
    }))
    .unwrap();
    let Outcome::QueueReady(r1) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: Some("kb_a".into()),
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert!(r1.items.is_empty());

    eng.execute(Request::QueueHeartbeat(QueueHeartbeatRequest {
        kb: Some("kb_a".into()),
        id: "ta-1".into(),
        worker_id: "w-1".into(),
        ttl_secs: Some(1200),
    }))
    .unwrap();

    // Simulate < v302 -> v303 SQLite cache upgrade backfill BEFORE release.
    let db_path = find_index_db(&cache_dir);
    {
        let idx = SqliteIndex::open(&db_path).unwrap();
        idx.connection()
            .execute_batch("DELETE FROM idx_durable_claim; PRAGMA user_version = 301;")
            .unwrap();
    }
    let upgraded = SqliteIndex::open(&db_path).unwrap();
    let backfilled = upgraded.get_durable_claim("kb_a", "ta-1").unwrap().unwrap();
    assert_eq!(backfilled.worker_id.as_deref(), Some("w-1"));
    drop(upgraded);

    eng.execute(Request::QueueRelease(QueueReleaseRequest {
        kb: Some("kb_a".into()),
        id: "ta-1".into(),
        worker_id: Some("w-1".into()),
        force: false,
    }))
    .unwrap();
    let Outcome::QueueReady(r2) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: Some("kb_a".into()),
            limit: 10,
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    else {
        panic!("expected QueueReady");
    };
    assert_eq!(r2.items.len(), 1);
    assert_eq!(r2.items[0].id, "ta-1");

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: Some("kb_b".into()),
        id: "tb-1".into(),
        worker_id: "secret-worker".into(),
        run_id: None,
        ttl_secs: Some(600),
        durable: true,
    }))
    .unwrap();
    let scoped_a = Principal::local("reader-a");
    let Outcome::QueueBoard(board_a) = eng
        .execute_as(
            &scoped_a,
            Request::QueueBoard(QueueBoardRequest {
                limit: Some(20),
                ..QueueBoardRequest::default()
            }),
        )
        .unwrap()
    else {
        panic!("expected QueueBoard");
    };
    assert!(board_a
        .lanes
        .values()
        .flatten()
        .all(|item| item.kb == "kb_a"));
}
