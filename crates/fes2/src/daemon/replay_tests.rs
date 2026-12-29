use super::{
    plan_replay, ReplayCursor, ReplayPlan, SseReplayBuffer, DEFAULT_SSE_REPLAY_CAPACITY,
    MAX_LOG_REPLAY_FRAMES,
};
use crate::daemon::events::DaemonEvent;
use fes2_engine::{AllowAllAuthorizer, Authorizer, ReplayLogPage};
use fes2_model::{Capability, ChangeRecord, ErrorCode, FesError, Principal};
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

/// The page the change log returns for `kbs` after `after`, given all its rows.
fn log_page(rows: &[ChangeRecord], kbs: &[&str], after: u64, limit: usize) -> ReplayLogPage {
    let mine: Vec<&ChangeRecord> = rows
        .iter()
        .filter(|r| kbs.contains(&r.kb.as_str()))
        .collect();
    let mut records: Vec<ChangeRecord> = mine
        .iter()
        .filter(|r| r.seq > after)
        .map(|r| (*r).clone())
        .collect();
    let more = records.len() > limit;
    records.truncate(limit);
    ReplayLogPage {
        epoch: "ab12cd34ef56".into(),
        records,
        oldest_available: mine.first().map_or(0, |r| r.seq),
        latest_seq: mine.last().map_or(0, |r| r.seq),
        gap: after > rows.last().map_or(0, |r| r.seq)
            || rows.first().is_some_and(|r| after + 1 < r.seq),
        more,
    }
}

fn replay_from(
    buf: &SseReplayBuffer,
    rows: &[ChangeRecord],
    reader: &str,
    since: u64,
) -> ReplayPlan {
    let kbs: &[&str] = if reader == "admin" {
        &["public", "secret"]
    } else {
        &["public"]
    };
    let ring = buf.snapshot_replay(since, &PublicOnlyAuth, &Principal::token(reader), None);
    plan_replay(ring, &ReplayCursor::Seq(since), |after| {
        Ok(log_page(rows, kbs, after, MAX_LOG_REPLAY_FRAMES))
    })
}

fn frames(plan: ReplayPlan) -> Vec<(u64, String)> {
    let ReplayPlan::Frames(frames) = plan else {
        panic!("expected frames, got {plan:?}");
    };
    frames.into_iter().map(|f| (f.seq, f.name)).collect()
}

fn seqs(plan: ReplayPlan) -> Vec<u64> {
    frames(plan).into_iter().map(|(seq, _)| seq).collect()
}

#[test]
fn replay_buffer_enforces_capacity_eviction_and_authz_filtering() {
    assert_eq!(DEFAULT_SSE_REPLAY_CAPACITY, 1024);
    let mut buf = SseReplayBuffer::new(3);
    let e1 = buf.record(
        DaemonEvent::for_kb("entry.created", "public".into(), json!({"extra": 1}))
            .with_id(Some("p-1".into()))
            .with_actor("admin")
            .with_changed_layers(vec!["body".into()])
            .with_seq(1),
    );
    let e2 = buf.record(
        DaemonEvent::for_kb("entry.created", "secret".into(), json!({"extra": 2}))
            .with_id(Some("s-1".into()))
            .with_actor("admin")
            .with_seq(2),
    );
    let e3 = buf.record(
        DaemonEvent::for_kb("entry.patched", "public".into(), json!({"extra": 3}))
            .with_id(Some("p-1".into()))
            .with_actor("admin")
            .with_seq(3),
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

    let mut rows = vec![
        change_rec(1, "public", "entry.created", Some("p-1")),
        change_rec(2, "secret", "entry.created", Some("s-1")),
        change_rec(3, "public", "entry.patched", Some("p-1")),
    ];
    let ReplayPlan::Frames(got) = replay_from(&buf, &rows, "reader", 1) else {
        panic!("expected frames");
    };
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].seq, 3);
    assert!(!got[0].data_json.contains("secret"));

    // Two more events: the buffer keeps [3, 4, 5], and the log supplies 2 to those who may read it.
    for seq in [4, 5] {
        buf.record(DaemonEvent::for_kb("entry.patched", "public".into(), json!({})).with_seq(seq));
        rows.push(change_rec(seq, "public", "entry.patched", Some("p-1")));
    }
    assert_eq!(seqs(replay_from(&buf, &rows, "admin", 1)), [2, 3, 4, 5]);
    assert_eq!(seqs(replay_from(&buf, &rows, "reader", 1)), [3, 4, 5]);
    assert_eq!(seqs(replay_from(&buf, &rows, "admin", 2)), [3, 4, 5]);

    // Once the log has dropped 2 as well, only a resync is honest; the buffer still covers 3 on.
    rows.drain(..2);
    assert_eq!(
        replay_from(&buf, &rows, "admin", 1),
        ReplayPlan::ResyncRequired {
            latest_seq: 5,
            oldest_available: 3,
        }
    );
    assert_eq!(seqs(replay_from(&buf, &rows, "admin", 2)), [3, 4, 5]);
}

#[test]
fn replay_resync_clamps_sequences_to_authorized_view() {
    // A daemon with only secret changes never tells an unauthorized reader their numbers.
    let mut secret_only = SseReplayBuffer::new(2);
    let mut rows = Vec::new();
    for seq in 1..=4 {
        secret_only
            .record(DaemonEvent::for_kb("entry.created", "secret".into(), json!({})).with_seq(seq));
        rows.push(change_rec(seq, "secret", "entry.created", None));
    }
    assert_eq!(
        replay_from(&secret_only, &rows, "reader", 0),
        ReplayPlan::UpToDate
    );
    assert_eq!(
        replay_from(&secret_only, &rows, "reader", 5),
        ReplayPlan::ResyncRequired {
            latest_seq: 0,
            oldest_available: 0,
        }
    );

    // Secret changes push a public one out of the buffer: the reader gets it from the log, is up
    // to date at any later point, and a resync names seq 1, never 3.
    let mut mixed = SseReplayBuffer::new(2);
    let mut rows = Vec::new();
    for (seq, kb) in [(1, "public"), (2, "secret"), (3, "secret")] {
        mixed.record(DaemonEvent::for_kb("entry.created", kb.into(), json!({})).with_seq(seq));
        rows.push(change_rec(seq, kb, "entry.created", None));
    }
    assert_eq!(seqs(replay_from(&mixed, &rows, "reader", 0)), [1]);
    for since in 1..=3 {
        assert_eq!(
            replay_from(&mixed, &rows, "reader", since),
            ReplayPlan::UpToDate
        );
    }
    assert_eq!(
        replay_from(&mixed, &rows, "reader", 4),
        ReplayPlan::ResyncRequired {
            latest_seq: 1,
            oldest_available: 1,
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
    let merged = plan_replay(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        &ReplayCursor::EpochSeq {
            epoch: "ab12cd34ef56".into(),
            seq: 5,
        },
        |_| Ok(log.clone()),
    );
    let ReplayPlan::Frames(frames) = merged else {
        panic!("expected frames");
    };
    assert_eq!(
        frames.iter().map(|f| f.seq).collect::<Vec<_>>(),
        vec![6, 10, 15]
    );

    let foreign = plan_replay(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        &ReplayCursor::EpochSeq {
            epoch: "000000000000".into(),
            seq: 5,
        },
        |_| Ok(log.clone()),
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
    let closed = plan_replay(
        buf.snapshot_replay(5, &AllowAllAuthorizer, &reader, None),
        &ReplayCursor::EpochSeq {
            epoch: "ab12cd34ef56".into(),
            seq: 5,
        },
        |_| Ok(empty_epoch.clone()),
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
    // One fs.synced for rows 1-2, one commit across two KBs for rows 3-4, and a row (5) that
    // another process logged.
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
    let rows = [
        change_rec(1, "public", "fs.changed", Some("a")),
        change_rec(2, "public", "fs.changed", Some("b")),
        change_rec(3, "public", "commit.created", None),
        change_rec(4, "secret", "commit.created", None),
        change_rec(5, "public", "entry.created", Some("other-process")),
    ];
    let named = |seq: u64, name: &str| (seq, name.to_owned());
    assert_eq!(
        frames(replay_from(&buf, &rows, "admin", 0)),
        [
            named(2, "fs.synced"),
            named(4, "commit.created"),
            named(5, "entry.created"),
        ]
    );
    // The reader is not told of the commit, although it may read row 3 in the log.
    assert_eq!(
        frames(replay_from(&buf, &rows, "reader", 0)),
        [named(2, "fs.synced"), named(5, "entry.created")]
    );
}

#[test]
fn an_event_whose_row_is_out_of_order_is_sent_unnumbered_and_replayed_from_the_log() {
    let mut buf = SseReplayBuffer::new(4);
    let event =
        |seq| DaemonEvent::for_kb("lease.changed", "public".into(), json!({})).with_seq(seq);
    assert_eq!(buf.record(event(2)).seq, 2);
    assert_eq!(buf.record(event(1)).seq, 0);
    let rows = [
        change_rec(1, "public", "lease.changed", Some("t")),
        change_rec(2, "public", "lease.changed", Some("t")),
    ];
    assert_eq!(seqs(replay_from(&buf, &rows, "reader", 0)), [1, 2]);
}

#[test]
fn a_change_across_more_files_than_the_replay_limit_replays_as_its_one_event() {
    let last = MAX_LOG_REPLAY_FRAMES as u64 + 10;
    let mut buf = SseReplayBuffer::new(4);
    buf.record(DaemonEvent::for_kb("fs.synced", "public".into(), json!({})).with_seq_span(2, last));
    let rows: Vec<ChangeRecord> = (1..=last + 1)
        .map(|seq| change_rec(seq, "public", "fs.changed", Some("x")))
        .collect();
    assert_eq!(
        seqs(replay_from(&buf, &rows, "reader", 0)),
        [1, last, last + 1]
    );

    // Without the event, that is too many rows to send one by one.
    let empty = SseReplayBuffer::new(4);
    assert!(matches!(
        replay_from(&empty, &rows, "reader", 0),
        ReplayPlan::ResyncRequired { .. }
    ));
}

#[test]
fn an_unreadable_log_asks_for_a_resync_rather_than_hiding_a_gap() {
    let mut buf = SseReplayBuffer::new(4);
    buf.record(DaemonEvent::for_kb("entry.created", "public".into(), json!({})).with_seq(3));
    let ring = buf.snapshot_replay(1, &PublicOnlyAuth, &Principal::token("reader"), None);
    let plan = plan_replay(ring, &ReplayCursor::Seq(1), |_| {
        Err(FesError::new(ErrorCode::IndexError, "busy"))
    });
    assert_eq!(
        plan,
        ReplayPlan::ResyncRequired {
            latest_seq: 3,
            oldest_available: 0,
        }
    );
}

#[test]
fn a_replayed_row_for_a_change_on_disk_is_an_fs_synced_event() {
    let payload = |op: &str, id: Option<&str>| -> Value {
        let evt = super::sse_event_from_change_record(change_rec(7, "public", op, id));
        assert_eq!(evt.name, "fs.synced");
        serde_json::from_str(&evt.data_json).unwrap()
    };
    let changed = payload("fs.changed", Some("a"));
    assert_eq!(
        (&changed["op"], &changed["seq"]),
        (&json!("fs.synced"), &json!(7))
    );
    assert_eq!(
        (&changed["changed_ids"], &changed["removed_ids"]),
        (&json!(["a"]), &json!([]))
    );
    assert!(changed["id"].is_null() && changed.get("truncated").is_none());
    assert_eq!(
        payload("fs.removed", Some("a"))["removed_ids"],
        json!(["a"])
    );
    // The log does not say which entries a full reindex touched, so the client must reload.
    assert_eq!(payload("fs.reindexed", None)["truncated"], true);
}
