#![allow(clippy::unwrap_used)]

use fes2_engine::{Authorizer, Engine};
use fes2_model::{
    Capability, CreateRequest, ErrorCode, InitRequest, InitTemplate, OrientRequest, Outcome,
    Principal, QueueAsksRequest, QueueBoardRequest, QueueCheckReadyRequest, QueueClaimRequest,
    QueueParkRequest, QueuePullNextRequest, QueuePulseRequest, QueueReadyRequest,
    QueueReviewQueueRequest, QueueUnparkRequest, Request, RpcEnvelope, SchemaRequest,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use tempfile::TempDir;

struct ReadOnlyAuthorizer;

impl Authorizer for ReadOnlyAuthorizer {
    fn permits(&self, _principal: &Principal, _kb: &str, capability: Capability) -> bool {
        matches!(capability, Capability::Read)
    }
}

fn create_entry(
    eng: &Engine,
    kb: Option<&str>,
    entry_type: &str,
    id: &str,
    fields: BTreeMap<String, serde_json::Value>,
    body: &str,
) {
    eng.execute(Request::Create(CreateRequest {
        kb: kb.map(str::to_owned),
        entry_type: entry_type.to_owned(),
        id: Some(id.to_owned()),
        title: format!("Title {id}"),
        summary: None,
        tags: Vec::new(),
        fields,
        body: body.to_owned(),
        dry_run: false,
    }))
    .unwrap();
}

fn seed_cross_kb_blocker_workspace(root: &Path, cache: &Path) -> Engine {
    std::fs::write(
        root.join(".fes2-library.toml"),
        "library = \"xkb\"\n\n[kbs.work]\npath = \"work\"\n\n[kbs.deps]\npath = \"deps\"\n",
    )
    .unwrap();
    let eng = Engine::new(root).with_cache_dir(cache);
    for kb in ["work", "deps"] {
        eng.execute(Request::Init(InitRequest {
            dir: root.join(kb),
            name: Some(kb.to_owned()),
            template: InitTemplate::Software,
        }))
        .unwrap();
    }
    for blk in ["blk-1", "blk-2"] {
        create_entry(
            &eng,
            Some("deps"),
            "backlog_item",
            blk,
            BTreeMap::from([
                ("kind".into(), json!("feature")),
                ("status".into(), json!("accepted")),
            ]),
            "Remote blocker.",
        );
    }
    create_entry(
        &eng,
        Some("work"),
        "backlog_item",
        "t-blocked",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
            ("blocked_by".into(), json!(["deps:blk-1"])),
        ]),
        "## Acceptance Criteria\n\n- Works.\n",
    );
    create_entry(
        &eng,
        Some("work"),
        "backlog_item",
        "t-dep",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("accepted")),
            ("depends_on".into(), json!(["deps:blk-2"])),
        ]),
        "## Acceptance Criteria\n\n- Works.\n",
    );
    create_entry(
        &eng,
        Some("work"),
        "backlog_item",
        "t-rev",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("review")),
            ("blocked_by".into(), json!(["deps:blk-1"])),
        ]),
        "Review item.",
    );
    create_entry(
        &eng,
        Some("work"),
        "backlog_item",
        "t-prop",
        BTreeMap::from([
            ("kind".into(), json!("feature")),
            ("status".into(), json!("proposed")),
            ("blocked_by".into(), json!(["deps:blk-1"])),
        ]),
        "Proposed item.",
    );
    eng
}

fn assert_work_kb_blocked_state(eng: &Engine, expect_ready: usize, expect_unblocked: bool) {
    let r = if let Outcome::QueueReady(v) = eng
        .execute(Request::QueueReady(QueueReadyRequest {
            kb: Some("work".into()),
            ..QueueReadyRequest::default()
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(r.total_ready, expect_ready);

    let c = if let Outcome::QueueCheckReady(v) = eng
        .execute(Request::QueueCheckReady(QueueCheckReadyRequest {
            kb: Some("work".into()),
            id: "t-blocked".into(),
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(c.ready, expect_unblocked, "reasons={:?}", c.reasons);
    assert_eq!(c.unresolved_blocked_by.is_empty(), expect_unblocked);

    let b = if let Outcome::QueueBoard(v) = eng
        .execute(Request::QueueBoard(QueueBoardRequest {
            kb: Some("work".into()),
            ..QueueBoardRequest::default()
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(b.ready_count, expect_ready);

    let rq = if let Outcome::QueueReviewQueue(v) = eng
        .execute(Request::QueueReviewQueue(QueueReviewQueueRequest {
            kb: Some("work".into()),
            limit: 10,
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(rq.items.len(), 1);
    assert_eq!(!rq.items[0].blocked, expect_unblocked);
}

fn pull_next_work(eng: &Engine) -> fes2_model::QueuePullNextOutcome {
    if let Outcome::QueuePullNext(v) = eng
        .execute(Request::QueuePullNext(QueuePullNextRequest {
            kb: Some("work".into()),
            worker_id: Some("w1".into()),
            ..QueuePullNextRequest::default()
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap()
}

fn assert_work_kb_pulse_blocked(eng: &Engine, expect_unblocked: bool) {
    let pulse = if let Outcome::QueuePulse(v) = eng
        .execute(Request::QueuePulse(QueuePulseRequest {
            kb: Some("work".into()),
            since: None,
            limit: 10,
        }))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(pulse.proposed.len(), 1);
    assert_eq!(!pulse.proposed[0].blocked, expect_unblocked);
}

#[test]
fn out_of_band_remote_blocker_edits_sync_on_single_kb_queue_commands() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let eng = seed_cross_kb_blocker_workspace(root, &root.join("cache"));

    assert_work_kb_blocked_state(&eng, 0, false);
    assert_work_kb_pulse_blocked(&eng, false);
    assert!(!pull_next_work(&eng).claimed);

    // Out-of-band filesystem edits directly to deps/*.md (no `fes sync` or `fes patch`)
    for blk in ["blk-1", "blk-2"] {
        let p = root.join("deps/backlog").join(format!("{blk}.md"));
        let raw = std::fs::read_to_string(&p).unwrap();
        let updated = raw.replace("status: accepted", "status: done") + "\n<!-- settled oob -->\n";
        std::fs::write(&p, updated).unwrap();
    }

    assert_work_kb_blocked_state(&eng, 2, true);
    assert_work_kb_pulse_blocked(&eng, true);
    let p1 = pull_next_work(&eng);
    assert!(p1.claimed);
    assert!(p1.item.is_some());
}

fn write_rich_claimable_kb(kb_dir: &Path) {
    std::fs::create_dir_all(kb_dir).unwrap();
    let yaml = r#"version: 2
name: rich_q
types:
  note:
    fields: {}
  task:
    default_path: "tasks/{id}.md"
    protocols:
      claimable:
        state: status
        assignee: owner
        priority: prio
        rank: order_rank
        blocked_by: blockers
        parked_awaiting: waiting_on
        retest_after: revisit_on
        ask: human_ask
        dispatchable_states: [open, ready]
        claimed_state: active
        release_state: open
        review_state: in_review
        approved_state: shipped
        write_through: true
        default_ttl_secs: 3600
        claimable_states: [open, ready, active]
        allow_reclaim_in_progress: true
        ask_for: owner
        ask_fields:
          for: owner
          kind: ask_kind
          park_until: snooze_until
        exclude_id_prefixes: [epic-]
        exclude_types: [container]
        exclude_assignees: [human-lead]
        exclude_if_present: [manual_gate]
        exclude_blocked: false
        exclude_fields:
          kind: [meta, epic]
          tier: 0
    state_machine:
      field: status
      initial: open
      settled: [shipped, cancelled]
      states: [open, ready, active, in_review, shipped, cancelled]
    fields:
      status: { type: select, options: [open, ready, active, in_review, shipped, cancelled], default: open, required: true }
      kind: { type: text }
      tier: { type: number }
      owner: { type: text }
      prio: { type: text }
      order_rank: { type: number }
      blockers: { type: ref_list, target_types: [task] }
      waiting_on: { type: text }
      revisit_on: { type: date }
      human_ask: { type: object }
      ask_kind: { type: text }
      snooze_until: { type: date }
      manual_gate: { type: boolean }
"#;
    std::fs::write(kb_dir.join("kb.yaml"), yaml).unwrap();
}

#[test]
fn schema_and_orient_expose_claimable_protocol_and_asks_keep_extra_fields() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("rich");
    write_rich_claimable_kb(&kb_dir);
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    let schema_out = if let Outcome::Schema(v) = eng
        .execute(Request::Schema(SchemaRequest::default()))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    let task_proto = schema_out.kbs[0].types["task"]
        .protocols
        .as_ref()
        .and_then(|p| p.claimable.as_ref())
        .unwrap();
    assert_eq!(task_proto.review_state, "in_review");
    assert_eq!(task_proto.approved_state, "shipped");
    assert_eq!(task_proto.dispatchable_states, vec!["open", "ready"]);
    assert_eq!(task_proto.claimable_states, vec!["open", "ready", "active"]);
    assert_eq!(task_proto.claimed_state.as_deref(), Some("active"));
    assert_eq!(task_proto.release_state.as_deref(), Some("open"));
    assert!(task_proto.write_through);
    assert_eq!(task_proto.default_ttl_secs, Some(3600));
    assert_eq!(task_proto.ask, "human_ask");
    assert_eq!(task_proto.ask_for.as_deref(), Some("owner"));
    assert_eq!(
        task_proto.ask_fields.get("for").map(String::as_str),
        Some("owner")
    );
    assert_eq!(task_proto.parked_awaiting, "waiting_on");
    assert_eq!(task_proto.retest_after, "revisit_on");
    assert_eq!(task_proto.exclude_id_prefixes, vec!["epic-"]);
    assert!(!task_proto.exclude_blocked);
    assert_eq!(task_proto.exclude_fields["tier"], vec![json!(0)]);
    assert!(schema_out.kbs[0].types["note"].protocols.is_none());

    let orient_out = if let Outcome::Orient(v) = eng
        .execute(Request::Orient(OrientRequest::default()))
        .unwrap()
    {
        Some(v)
    } else {
        None
    }
    .unwrap();
    let orient_cl = orient_out.kbs[0].types["task"]
        .protocols
        .as_ref()
        .and_then(|p| p.claimable.as_ref())
        .unwrap();
    assert_eq!(orient_cl, task_proto);

    create_entry(
        &eng,
        None,
        "task",
        "t-ask",
        BTreeMap::from([
            ("status".into(), json!("open")),
            (
                "human_ask".into(),
                json!({
                    "for": "alice",
                    "kind": "decision",
                    "question": "Approve rollout?",
                    "context": "Staging passed 100%",
                    "options": ["approve", "hold"],
                    "urgent": true
                }),
            ),
        ]),
        "Body.",
    );
    let asks_out = eng
        .execute(Request::QueueAsks(QueueAsksRequest {
            kb: None,
            for_actor: Some("alice".into()),
            kind: Some("decision".into()),
            limit: 10,
        }))
        .unwrap();
    let env_json = serde_json::to_string(&RpcEnvelope::success(asks_out)).unwrap();
    let decoded = RpcEnvelope::from_json_str(&env_json).unwrap();
    let asks = if let Outcome::QueueAsks(v) = decoded.result.unwrap() {
        Some(v)
    } else {
        None
    }
    .unwrap();
    assert_eq!(asks.total, 1);
    let ask_val = serde_json::to_value(&asks.items[0].ask).unwrap();
    assert_eq!(ask_val["for"], "alice");
    assert_eq!(ask_val["kind"], "decision");
    assert_eq!(ask_val["question"], "Approve rollout?");
    assert_eq!(ask_val["context"], "Staging passed 100%");
    assert_eq!(ask_val["options"], json!(["approve", "hold"]));
    assert_eq!(ask_val["urgent"], true);
}

fn unpark_req(
    id: &str,
    worker_id: Option<&str>,
    expect_hash: Option<String>,
    dry_run: bool,
    force: bool,
) -> Request {
    Request::QueueUnpark(QueueUnparkRequest {
        kb: None,
        id: id.into(),
        worker_id: worker_id.map(str::to_owned),
        expect_hash,
        dry_run,
        force,
        answer: None,
        author: None,
    })
}

fn unwrap_write(out: Outcome) -> fes2_model::WriteOutcome {
    if let Outcome::Write(v) = out {
        Some(v)
    } else {
        None
    }
    .unwrap()
}

#[test]
fn unpark_honors_custom_slots_cas_dry_run_authz_and_leases() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("rich");
    let cache = tmp.path().join("cache");
    write_rich_claimable_kb(&kb_dir);
    let eng = Engine::new(&kb_dir).with_cache_dir(&cache);

    create_entry(
        &eng,
        None,
        "task",
        "t-park",
        BTreeMap::from([("status".into(), json!("open"))]),
        "Keep untouched body.",
    );
    create_entry(&eng, None, "note", "n-plain", BTreeMap::new(), "Plain.");
    let parked = unwrap_write(
        eng.execute(Request::QueuePark(QueueParkRequest {
            kb: None,
            id: "t-park".into(),
            worker_id: None,
            awaiting: "vendor-key".into(),
            retest_after: Some("2027-01-15".into()),
            expect_hash: None,
            force: false,
        }))
        .unwrap(),
    );
    let parked_hash = parked.content_hash;

    assert_eq!(
        eng.execute(unpark_req("n-plain", None, None, false, false))
            .unwrap_err()
            .code,
        ErrorCode::ProtocolNotBound
    );
    let ro_eng = Engine::new(&kb_dir)
        .with_cache_dir(&cache)
        .with_authorizer(std::sync::Arc::new(ReadOnlyAuthorizer));
    assert_eq!(
        ro_eng
            .execute(unpark_req("t-park", None, None, false, false))
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    assert_eq!(
        eng.execute(unpark_req(
            "t-park",
            None,
            Some("blake3:0000000000000000".into()),
            false,
            false
        ))
        .unwrap_err()
        .code,
        ErrorCode::Conflict
    );

    let dry = unwrap_write(
        eng.execute(unpark_req(
            "t-park",
            None,
            Some(parked_hash.clone()),
            true,
            false,
        ))
        .unwrap(),
    );
    assert!(dry.dry_run && dry.changed);
    assert!(dry.diff.as_deref().unwrap_or("").contains("-waiting_on:"));
    assert!(dry.diff.as_deref().unwrap_or("").contains("-revisit_on:"));

    let unparked = unwrap_write(
        eng.execute(unpark_req("t-park", None, Some(parked_hash), false, false))
            .unwrap(),
    );
    assert!(unparked.changed && !unparked.dry_run);
    let disk_after = std::fs::read_to_string(kb_dir.join("tasks/t-park.md")).unwrap();
    assert!(!disk_after.contains("waiting_on:") && !disk_after.contains("revisit_on:"));
    assert!(disk_after.contains("Keep untouched body."));
    assert!(
        !unwrap_write(
            eng.execute(unpark_req("t-park", None, None, false, false))
                .unwrap()
        )
        .changed
    );

    eng.execute(Request::QueueClaim(QueueClaimRequest {
        kb: None,
        id: "t-park".into(),
        worker_id: "w1".into(),
        run_id: None,
        ttl_secs: Some(600),
        durable: false,
    }))
    .unwrap();
    assert_eq!(
        eng.execute(unpark_req("t-park", Some("w2"), None, false, false))
            .unwrap_err()
            .code,
        ErrorCode::LeaseHeld
    );
    eng.execute(unpark_req("t-park", Some("w2"), None, false, true))
        .unwrap();
}

#[test]
fn claim_rejects_settled_excluded_and_non_claimable_entries() {
    let tmp = TempDir::new().unwrap();
    let kb_dir = tmp.path().join("rich");
    write_rich_claimable_kb(&kb_dir);
    let eng = Engine::new(&kb_dir).with_cache_dir(tmp.path().join("cache"));

    create_entry(&eng, None, "note", "n-plain", BTreeMap::new(), "Plain.");
    create_entry(
        &eng,
        None,
        "task",
        "t-shipped",
        BTreeMap::from([("status".into(), json!("shipped"))]),
        "Done.",
    );
    create_entry(
        &eng,
        None,
        "task",
        "epic-root",
        BTreeMap::from([("status".into(), json!("open"))]),
        "Epic.",
    );

    for (id, expected) in [
        ("t-shipped", ErrorCode::TransitionDenied),
        ("epic-root", ErrorCode::ValidationFailed),
        ("n-plain", ErrorCode::ProtocolNotBound),
    ] {
        let err = eng
            .execute(Request::QueueClaim(QueueClaimRequest {
                kb: None,
                id: id.into(),
                worker_id: "w1".into(),
                run_id: None,
                ttl_secs: None,
                durable: false,
            }))
            .unwrap_err();
        assert_eq!(err.code, expected, "id={id}");
    }
}
