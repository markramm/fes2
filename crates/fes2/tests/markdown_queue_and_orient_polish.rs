#![allow(clippy::unwrap_used)]

use chrono::{TimeZone, Utc};
use fes2::cli_args::OutputFormat;
use fes2::render::{render_outcome_with_view, RenderView};
use fes2_model::{
    CompromisedDep, EntryHit, EntryProjection, EpistemicState, EpistemicSummary, ErrorCode,
    HealthOutcome, LeaseOutcome, LeaseRecord, LeaseScope, LeftOutItem, MatchVerdict, MetaKind,
    MetaRecord, MetaRecordWithStatus, OrientOutcome, Outcome, PulseEvent, QueryOutcome,
    QueueAskItem, QueueAskSpec, QueueAsksOutcome, QueueBoardOutcome, QueueCheckReadyOutcome,
    QueueItem, QueueOldestItem, QueueOldestOutcome, QueueParkedItem, QueuePullNextOutcome,
    QueuePulseOutcome, QueueReadyOutcome, QueueRetestDueOutcome, QueueReviewOutcome,
    QueueReviewQueueOutcome, ReviewVerdict, UnreadableKb, VerificationStatus,
};
use std::collections::BTreeMap;

fn sample_lease() -> LeaseRecord {
    let ts = Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap();
    LeaseRecord {
        kb: "sw".into(),
        id: "t-1".into(),
        worker_id: "worker-\x1b[31ma".into(),
        run_id: Some("run-42".into()),
        claimed_at: ts,
        heartbeat_at: ts,
        expires_at: ts,
        scope: LeaseScope::LocalCache,
    }
}

fn sample_queue_item() -> QueueItem {
    QueueItem {
        entry_ref: "sw:t-1".into(),
        kb: "sw".into(),
        id: "t-1".into(),
        title: "Fix | \x1b[31mLeak".into(),
        entry_type: "backlog_item".into(),
        disk_status: "accepted".into(),
        effective_status: "in_progress".into(),
        priority: Some("high".into()),
        rank: Some(1.0),
        blocked_by: Vec::new(),
        depends_on: Vec::new(),
        blocked: true,
        parked: true,
        parked_awaiting: Some("ops".into()),
        retest_after: Some("2026-07-01".into()),
        lease: Some(sample_lease()),
        epistemic_state: EpistemicState::Unverified,
        content_hash: None,
    }
}

fn sample_meta_record() -> MetaRecord {
    let ts = Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap();
    MetaRecord {
        id: "m-1".into(),
        ts,
        author: "rev-\x1b[32m1".into(),
        kind: MetaKind::Verification,
        target: "entry".into(),
        quote: None,
        value_hash: Some("blake3:abc".into()),
        anchored_excerpt: None,
        anchored_excerpt_truncated: false,
        source_ref: Some("https://example.org".into()),
        scope: None,
        verdict: Some("verified".into()),
        resolved: false,
        supersedes: None,
        data: BTreeMap::new(),
        note: "Checked \x1b[31mdata".into(),
    }
}

fn assert_md_sanitized(label: &str, outcome: &Outcome, needles: &[&str]) {
    let md = render_outcome_with_view(outcome, OutputFormat::Markdown, RenderView::default());
    assert!(!md.contains('\x1b'), "{label} leaked ANSI ESC:\n{md}");
    for needle in needles {
        assert!(md.contains(needle), "{label} missing '{needle}':\n{md}");
    }
}

#[test]
fn markdown_renders_queue_board_ready_check_and_review_variants_sanitized() {
    let item = sample_queue_item();
    let lease = sample_lease();

    assert_md_sanitized(
        "board",
        &Outcome::QueueBoard(QueueBoardOutcome {
            library: "lib".into(),
            lane_order: vec!["Ready".into()],
            lanes: BTreeMap::from([("Ready".into(), vec![item.clone()])]),
            lane_totals: BTreeMap::from([("Ready".into(), 3)]),
            summary: false,
            active_leases: vec![lease.clone()],
            ready_count: 1,
            proposed_count: 0,
            warnings: Vec::new(),
        }),
        &[
            "## Queue Board",
            "| Lane | Ref |",
            "leased:worker-",
            "+2 more",
        ],
    );
    assert_md_sanitized(
        "ready",
        &Outcome::QueueReady(QueueReadyOutcome {
            library: "lib".into(),
            total_ready: 1,
            items: vec![item.clone()],
            skipped_files: Vec::new(),
            graph_truncated: false,
        }),
        &[
            "## Ready Queue",
            "| Ref | Priority | Status | Lease | Title |",
        ],
    );
    assert_md_sanitized(
        "check_ready",
        &Outcome::QueueCheckReady(QueueCheckReadyOutcome {
            library: "lib".into(),
            entry_ref: "sw:t-1".into(),
            kb: "sw".into(),
            id: "t-1".into(),
            title: "Task".into(),
            entry_type: "backlog_item".into(),
            ready: false,
            status: "accepted".into(),
            effective_status: "in_progress".into(),
            active_lease: Some(lease),
            lease_ttl_remaining_secs: Some(300),
            unresolved_blocked_by: vec!["sw:b-1".into()],
            unresolved_depends_on: vec!["sw:d-1".into()],
            missing_gates: vec!["has_field:summary".into()],
            parked_awaiting: Some("ops".into()),
            retest_after: Some("2026-07-01".into()),
            reasons: vec!["blocked by sw:b-1".into()],
        }),
        &[
            "## Ready Check",
            "TTL remaining: `300s`",
            "Unresolved `blocked_by`",
            "Missing gates:",
        ],
    );
    assert_md_sanitized(
        "review_queue",
        &Outcome::QueueReviewQueue(QueueReviewQueueOutcome {
            library: "lib".into(),
            total: 1,
            items: vec![item],
        }),
        &[
            "## Review Queue",
            "| Ref | Priority | Status | Lease | Blocked | Title |",
        ],
    );
}

#[test]
fn markdown_renders_queue_oldest_retest_and_asks_sanitized() {
    let item = sample_queue_item();

    assert_md_sanitized(
        "oldest",
        &Outcome::QueueOldest(QueueOldestOutcome {
            library: "lib".into(),
            total_ready: 1,
            items: vec![QueueOldestItem {
                item: item.clone(),
                created_at: Some("2026-01-01".into()),
                mtime_ns: 0,
            }],
        }),
        &["## Oldest Ready Items", "| Ref | Age |", "2026-01-01"],
    );
    assert_md_sanitized(
        "retest_due",
        &Outcome::QueueRetestDue(QueueRetestDueOutcome {
            library: "lib".into(),
            total: 1,
            items: vec![QueueParkedItem {
                item,
                parked_awaiting: Some("ops".into()),
                retest_after: Some("2026-05-01".into()),
            }],
        }),
        &["## Retest Due", "| Ref | Retest After |", "2026-05-01"],
    );
    assert_md_sanitized(
        "asks",
        &Outcome::QueueAsks(QueueAsksOutcome {
            library: "lib".into(),
            total: 2,
            items: vec![QueueAskItem {
                entry_ref: "sw:t-1".into(),
                kb: "sw".into(),
                id: "t-1".into(),
                title: "Need key".into(),
                entry_type: "backlog_item".into(),
                status: "accepted".into(),
                priority: Some("high".into()),
                rank: None,
                ask: QueueAskSpec {
                    for_actor: Some("human".into()),
                    kind: Some("approval".into()),
                    ..Default::default()
                },
                parked_awaiting: None,
                retest_after: None,
                from_fallback: false,
                content_hash: None,
            }],
        }),
        &["## Open Asks", "| Ref | For | Kind |", "+1 more"],
    );
}

#[test]
fn markdown_renders_queue_pull_review_lease_and_pulse_sanitized() {
    let item = sample_queue_item();
    let lease = sample_lease();
    let meta_rec = sample_meta_record();
    assert_md_sanitized(
        "pull_next",
        &Outcome::QueuePullNext(QueuePullNextOutcome {
            library: "lib".into(),
            claimed: true,
            item: Some(item.clone()),
            lease: Some(lease.clone()),
            orient: None,
            warnings: Vec::new(),
        }),
        &["## Pull Next", "Claimed: `sw:t-1`", "Run: `run-42`"],
    );
    assert_md_sanitized(
        "pull_next_empty",
        &Outcome::QueuePullNext(QueuePullNextOutcome {
            library: "lib".into(),
            claimed: false,
            item: None,
            lease: None,
            orient: None,
            warnings: Vec::new(),
        }),
        &["## Pull Next", "_Queue empty (0 ready items)._"],
    );
    assert_md_sanitized(
        "review",
        &Outcome::QueueReview(QueueReviewOutcome {
            library: "lib".into(),
            kb: "sw".into(),
            id: "t-1".into(),
            verdict: ReviewVerdict::Approved,
            from_status: "review".into(),
            to_status: "done".into(),
            review_id: "m-rev-1".into(),
            lease: Some(lease.clone()),
        }),
        &[
            "## Queue Review",
            "Verdict: `approved`",
            "`review` -> `done`",
        ],
    );
    assert_md_sanitized(
        "lease",
        &Outcome::Lease(LeaseOutcome {
            library: "lib".into(),
            kb: "sw".into(),
            id: "t-1".into(),
            action: "claimed".into(),
            lease: Some(lease.clone()),
            warnings: Vec::new(),
        }),
        &["## Lease: `sw:t-1`", "Action: `claimed`", "Run: `run-42`"],
    );
    assert_md_sanitized(
        "pulse",
        &Outcome::QueuePulse(QueuePulseOutcome {
            library: "lib".into(),
            active_leases: vec![lease],
            proposed: vec![item],
            recent_meta: vec![PulseEvent {
                kb: "sw".into(),
                id: "t-1".into(),
                entry_ref: "sw:t-1".into(),
                record: meta_rec,
            }],
        }),
        &[
            "## Queue Pulse",
            "### Active Leases",
            "### Proposed",
            "### Recent Meta",
        ],
    );
}

fn sample_entry_projection() -> EntryProjection {
    EntryProjection {
        library: "lib".into(),
        entry_ref: "sw:c-1".into(),
        kb: "sw".into(),
        id: "c-1".into(),
        title: "Claim \x1b[31mOne".into(),
        entry_type: "claim".into(),
        path: "claims/c-1.md".into(),
        content_hash: "blake3:1111".into(),
        frontmatter_hash: "blake3:2222".into(),
        body_hash: "blake3:3333".into(),
        frontmatter_lines: (1, 5),
        body_lines: (6, 20),
        fields: BTreeMap::new(),
        meta_fields: None,
        kb_meta: None,
        meta_field_stale: Vec::new(),
        meta_field_orphaned: Vec::new(),
        epistemic: EpistemicSummary {
            state: EpistemicState::Compromised,
            verified_anchors: 1,
            stale_anchors: 0,
            negative_sweeps: 0,
            open_challenges: 0,
            supported_by: Vec::new(),
            compromised_premises: vec![CompromisedDep {
                kb: "sw".into(),
                id: "p-1".into(),
                state: EpistemicState::Refuted,
                reason: "disproved \x1b[31mupstream".into(),
            }],
            contradicted_by: vec!["sw:contra-1".into()],
        },
        spans: Vec::new(),
        outline: None,
        body: "Truncated prose body.".into(),
        body_truncated: true,
        meta_tail: vec![MetaRecordWithStatus {
            record: sample_meta_record(),
            verification_status: Some(VerificationStatus::Fresh),
            stale_diff: None,
        }],
        omitted: Vec::new(),
        meta_tail_omitted: BTreeMap::from([("work_log".into(), 4)]),
        from_index: false,
        warnings: Vec::new(),
    }
}

#[test]
fn markdown_surfaces_entry_and_orient_truncation_epistemics_lease_meta_tail_and_left_out() {
    let entry = sample_entry_projection();
    assert_md_sanitized(
        "entry",
        &Outcome::Entry(Box::new(entry.clone())),
        &[
            "Compromised premise",
            "`sw:p-1`",
            "Contradicted by:",
            "`sw:contra-1`",
            "body truncated",
            "### Meta Tail (1)",
            "FRESH",
            "Omitted older: `work_log`=4",
        ],
    );

    assert_md_sanitized(
        "orient",
        &Outcome::Orient(Box::new(OrientOutcome {
            library: "lib".into(),
            profile: Some("dev".into()),
            focal_entry: Some(entry),
            lease: Some(sample_lease()),
            left_out: vec![LeftOutItem {
                section: "supports".into(),
                id: "sw:p-2".into(),
                reason: "budget exceeded".into(),
            }],
            ..Default::default()
        })),
        &[
            "Lease: `sw:t-1`",
            "Run: `run-42`",
            "Compromised premise",
            "Contradicted by:",
            "body truncated at",
            "### Meta Tail (1)",
            "## Left Out (1)",
            "| supports | `sw:p-2` | budget exceeded |",
        ],
    );
}

#[test]
fn markdown_surfaces_unreadable_kbs_and_hit_model_truncation_sanitized() {
    let unrd = vec![UnreadableKb {
        kb: "secret-\x1b[31mkb".into(),
        path: "/missing".into(),
        error_code: ErrorCode::IoError,
        reason: "permission denied".into(),
    }];

    assert_md_sanitized(
        "health",
        &Outcome::Health(HealthOutcome {
            library: "lib".into(),
            cache_db_path: "/tmp/c.db".into(),
            total_entries: 1,
            kbs: vec!["pub".into()],
            unreadable_kbs: unrd.clone(),
        }),
        &[
            "## Library Health",
            "Unreadable KBs:",
            "`secret-\\x1b[31mkb`",
        ],
    );

    assert_md_sanitized(
        "query",
        &Outcome::Query(Box::new(QueryOutcome {
            library: "lib".into(),
            match_verdict: MatchVerdict::Strong,
            match_basis: Vec::new(),
            searched: vec!["pub".into()],
            not_searched: Vec::new(),
            total: 1,
            hits: vec![EntryHit {
                entry_ref: "pub:doc-1".into(),
                kb: "pub".into(),
                id: "doc-1".into(),
                title: "Long \x1b[31mDoc".into(),
                entry_type: "note".into(),
                path: "notes/doc-1.md".into(),
                content_hash: "blake3:1111".into(),
                summary: None,
                epistemic_state: EpistemicState::Unverified,
                score: None,
                snippet: None,
                fields: BTreeMap::new(),
                meta_fields: None,
                body_truncated_by_model: true,
            }],
            tag_matches: Vec::new(),
            identifier_matches: Vec::new(),
            facets: BTreeMap::new(),
            aggregations: BTreeMap::new(),
            unreadable_kbs: unrd,
            skipped_files: Vec::new(),
            filters_applied: Vec::new(),
            filters_dropped: Vec::new(),
            truncated_by: None,
            graph_truncated: false,
            body_truncated_by_model: true,
        })),
        &[
            "## Query Results",
            "Unreadable: `secret-\\x1b[31mkb`",
            "Long \\x1b[31mDoc [body_truncated_by_model]",
        ],
    );
}
