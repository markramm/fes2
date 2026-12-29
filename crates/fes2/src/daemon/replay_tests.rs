use super::{
    resolve_replay_with_log, ReplayCursor, ReplayPlan, SseReplayBuffer, DEFAULT_SSE_REPLAY_CAPACITY,
};
use crate::daemon::events::DaemonEvent;
use fes2_engine::{AllowAllAuthorizer, Authorizer, ReplayLogPage};
use fes2_model::{Capability, ChangeRecord, Principal};
use serde_json::{json, Value};

struct PublicOnlyAuth;

impl Authorizer for PublicOnlyAuth {
    fn permits(&self, principal: &Principal, kb: &str, cap: Capability) -> bool {
        principal.actor == "admin" || (kb == "public" && matches!(cap, Capability::Read))
    }
}

fn change_rec(seq: u64, kb: &str, op: &str, id: Option<&str>) -> ChangeRecord {
    ChangeRecord {
        seq,
        ts: "2026-12-29T00:00:00.000Z".into(),
        kb: kb.into(),
        id: id.map(str::to_owned),
        path: None,
        op: op.into(),
        actor: "a".into(),
        changed_layers: Vec::new(),
    }
}

#[test]
fn replay_buffer_enforces_capacity_eviction_and_authz_filtering() {
    assert_eq!(DEFAULT_SSE_REPLAY_CAPACITY, 1024);
    let mut buf = SseReplayBuffer::new(3);
    let e1 = buf.record(
        DaemonEvent::for_kb("entry.created", "public".into(), json!({"extra": 1}))
            .with_id(Some("p-1".into()))
            .with_actor("admin")
            .with_changed_layers(vec!["body".into()]),
    );
    let e2 = buf.record(
        DaemonEvent::for_kb("entry.created", "secret".into(), json!({"extra": 2}))
            .with_id(Some("s-1".into()))
            .with_actor("admin"),
    );
    let e3 = buf.record(
        DaemonEvent::for_kb("entry.patched", "public".into(), json!({"extra": 3}))
            .with_id(Some("p-1".into()))
            .with_actor("admin"),
    );
    assert_eq!((e1.seq, e2.seq, e3.seq), (1, 2, 3));

    let parsed: Value = serde_json::from_str(&e1.data_json).unwrap();
    assert_eq!(parsed["seq"], 1);
    assert_eq!(parsed["op"], "entry.created");
    assert_eq!(parsed["kb"], "public");
    assert_eq!(parsed["id"], "p-1");
    assert_eq!(parsed["actor"], "admin");
    assert_eq!(parsed["changed_layers"], json!(["body"]));
    assert_eq!(parsed["extra"], 1);
    assert!(parsed["ts"].as_str().is_some());

    let reader = Principal::token("reader");
    let plan = buf.plan_replay(1, &PublicOnlyAuth, &reader, None);
    let ReplayPlan::Frames(frames) = plan else {
        panic!("expected frames");
    };
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].seq, 3);
    assert!(!frames[0].data_json.contains("secret"));

    // Push 2 more events -> ring retains [3, 4, 5], evicting 1 and 2.
    let _ = buf.record(DaemonEvent::for_kb(
        "entry.patched",
        "public".into(),
        json!({}),
    ));
    let _ = buf.record(DaemonEvent::for_kb(
        "entry.patched",
        "public".into(),
        json!({}),
    ));
    assert_eq!(
        buf.plan_replay(1, &AllowAllAuthorizer, &reader, None),
        ReplayPlan::ResyncRequired {
            latest_seq: 5,
            oldest_available: 3,
        }
    );
    // For PublicOnlyAuth, evicted seq 2 belonged to `secret`, so since_seq=1 must NOT
    // trigger a spurious resync or leak secret seqs.
    let ReplayPlan::Frames(pub_from_1) = buf.plan_replay(1, &PublicOnlyAuth, &reader, None) else {
        panic!("reader since_seq=1 should replay [3, 4, 5] without spurious resync");
    };
    assert_eq!(
        pub_from_1.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![3, 4, 5]
    );
    let ReplayPlan::Frames(from_2) = buf.plan_replay(2, &AllowAllAuthorizer, &reader, None) else {
        panic!("since_seq=2 with oldest=3 must replay [3, 4, 5]");
    };
    assert_eq!(
        from_2.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![3, 4, 5]
    );
}

#[test]
fn replay_resync_clamps_sequences_to_authorized_view() {
    let reader = Principal::token("reader");

    // Secret-only daemon must never leak global sequence numbers to an unauthorized reader.
    let mut secret_only = SseReplayBuffer::new(2);
    for i in 1..=4 {
        let _ = secret_only.record(DaemonEvent::for_kb(
            "entry.created",
            "secret".into(),
            json!({ "i": i }),
        ));
    }
    assert_eq!(
        secret_only.plan_replay(0, &PublicOnlyAuth, &reader, None),
        ReplayPlan::UpToDate
    );
    assert_eq!(
        secret_only.plan_replay(5, &PublicOnlyAuth, &reader, None),
        ReplayPlan::ResyncRequired {
            latest_seq: 0,
            oldest_available: 0,
        }
    );

    // Secret burst evicting a public event: reader caught up at seq 1 is UpToDate;
    // reader behind at seq 0 gets ResyncRequired clamped to latest_seq=1 (never seq 3).
    let mut mixed = SseReplayBuffer::new(2);
    let _ = mixed.record(DaemonEvent::for_kb(
        "entry.created",
        "public".into(),
        json!({}),
    ));
    let _ = mixed.record(DaemonEvent::for_kb(
        "entry.created",
        "secret".into(),
        json!({}),
    ));
    let _ = mixed.record(DaemonEvent::for_kb(
        "entry.created",
        "secret".into(),
        json!({}),
    ));
    assert_eq!(
        mixed.plan_replay(1, &PublicOnlyAuth, &reader, None),
        ReplayPlan::UpToDate
    );
    assert_eq!(
        mixed.plan_replay(0, &PublicOnlyAuth, &reader, None),
        ReplayPlan::ResyncRequired {
            latest_seq: 1,
            oldest_available: 0,
        }
    );
}

#[test]
fn record_uses_event_seq_and_merges_pre_startup_log_and_rejects_foreign_or_empty_epoch() {
    assert_eq!(
        ReplayCursor::parse_str("42").unwrap(),
        ReplayCursor::Seq(42)
    );
    assert_eq!(
        ReplayCursor::parse_str("ab12cd34ef56:7").unwrap(),
        ReplayCursor::EpochSeq {
            epoch: "ab12cd34ef56".into(),
            seq: 7,
        }
    );
    assert!(ReplayCursor::parse_str("soon").is_err());
    assert!(ReplayCursor::parse_str("zzzz:7").is_err());

    // Simulate daemon restarted when log already held seq 6 (`startup_seq = 6`).
    let mut buf = SseReplayBuffer::new_with_startup_seq(2, 6);
    let e10 =
        buf.record(DaemonEvent::for_kb("entry.created", "public".into(), json!({})).with_seq(10));
    let e15 =
        buf.record(DaemonEvent::for_kb("entry.patched", "public".into(), json!({})).with_seq(15));
    assert_eq!((e10.seq, e15.seq), (10, 15));

    let reader = Principal::token("reader");
    let log = ReplayLogPage {
        epoch: "ab12cd34ef56".into(),
        records: vec![
            change_rec(6, "public", "entry.created", Some("p-6")),
            change_rec(10, "public", "entry.created", Some("p-10")),
            change_rec(15, "public", "entry.patched", Some("p-15")),
        ],
        oldest_available: 6,
        latest_seq: 15,
        gap: false,
        more: false,
    };
    let merged = resolve_replay_with_log(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        log.clone(),
        &ReplayCursor::EpochSeq {
            epoch: "ab12cd34ef56".into(),
            seq: 5,
        },
    );
    let ReplayPlan::Frames(frames) = merged else {
        panic!("expected frames");
    };
    assert_eq!(
        frames.iter().map(|f| f.seq).collect::<Vec<_>>(),
        vec![6, 10, 15]
    );

    let foreign = resolve_replay_with_log(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        log.clone(),
        &ReplayCursor::EpochSeq {
            epoch: "000000000000".into(),
            seq: 5,
        },
    );
    assert_eq!(
        foreign,
        ReplayPlan::ResyncRequired {
            latest_seq: 15,
            oldest_available: 6,
        }
    );

    // Empty epoch must fail closed when an explicit `<epoch>:<seq>` cursor is given.
    let mut empty_epoch = log;
    empty_epoch.epoch.clear();
    let closed = resolve_replay_with_log(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        empty_epoch,
        &ReplayCursor::EpochSeq {
            epoch: "ab12cd34ef56".into(),
            seq: 5,
        },
    );
    assert_eq!(
        closed,
        ReplayPlan::ResyncRequired {
            latest_seq: 15,
            oldest_available: 6,
        }
    );
}

#[test]
fn replay_preserves_concurrent_live_events_and_coalesced_spans_and_multi_kb_authz() {
    let admin = Principal::token("admin");
    let reader = Principal::token("reader");

    // 1. Multi-file fs.synced covering seq 1..=2 and multi-KB commit covering seq 3..=4.
    let mut buf = SseReplayBuffer::new_with_startup_seq(8, 0);
    buf.record(
        DaemonEvent::for_kb(
            "fs.synced",
            "public".into(),
            json!({"changed_ids": ["a", "b"]}),
        )
        .with_seq_span(1, 2),
    );
    buf.record(
        DaemonEvent::for_kbs(
            "commit.created",
            vec!["public".into(), "secret".into()],
            json!({"committed_kbs": ["public", "secret"]}),
        )
        .with_seq_span(3, 4),
    );

    // Log also already contains a concurrent write at seq 5 (already buffered in live `rx`).
    let admin_log = ReplayLogPage {
        epoch: "abcd".into(),
        records: vec![
            change_rec(1, "public", "fs.changed", Some("a")),
            change_rec(2, "public", "fs.changed", Some("b")),
            change_rec(3, "public", "commit.created", None),
            change_rec(4, "secret", "commit.created", None),
            change_rec(5, "public", "entry.created", Some("live-race")),
        ],
        oldest_available: 1,
        latest_seq: 5,
        gap: false,
        more: false,
    };
    let ReplayPlan::Frames(admin_frames) = resolve_replay_with_log(
        buf.snapshot_replay(0, &PublicOnlyAuth, &admin, None),
        admin_log,
        &ReplayCursor::Seq(0),
    ) else {
        panic!("expected admin frames");
    };
    // Admin gets exactly the 2 ring events [2 (fs.synced), 4 (commit.created)];
    // seq 1 and 3 are covered by the ring spans, and seq 5 is left for live `rx`.
    assert_eq!(
        admin_frames
            .iter()
            .map(|f| (f.seq, f.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, "fs.synced"), (4, "commit.created")]
    );

    // Restricted `reader` must NOT receive the withheld multi-KB commit (seq 3) from the log.
    let reader_log = ReplayLogPage {
        epoch: "abcd".into(),
        records: vec![
            change_rec(1, "public", "fs.changed", Some("a")),
            change_rec(2, "public", "fs.changed", Some("b")),
            change_rec(3, "public", "commit.created", None),
            change_rec(5, "public", "entry.created", Some("live-race")),
        ],
        oldest_available: 1,
        latest_seq: 5,
        gap: false,
        more: false,
    };
    let ReplayPlan::Frames(reader_frames) = resolve_replay_with_log(
        buf.snapshot_replay(0, &PublicOnlyAuth, &reader, None),
        reader_log,
        &ReplayCursor::Seq(0),
    ) else {
        panic!("expected reader frames");
    };
    assert_eq!(
        reader_frames
            .iter()
            .map(|f| (f.seq, f.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(2, "fs.synced")]
    );
}
