//! Text output for queue, lease and commit outcomes.

use crate::render::outline::{graph_truncated_note, skipped_files_note};
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use crate::render::style::{format_lease_expiry, styled_status_label};
use fes2_model::{
    CommitOutcome, LeaseOutcome, LeaseRecord, LeaseScope, QueueAsksOutcome, QueueBoardOutcome,
    QueueCheckReadyOutcome, QueueOldestOutcome, QueuePullNextOutcome, QueuePulseOutcome,
    QueueReadyOutcome, QueueRetestDueOutcome, QueueReviewOutcome, QueueReviewQueueOutcome,
};

pub fn render_queue_check_ready_text(c: &QueueCheckReadyOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {} ready={} (status={}, effective={})",
        s_in(&c.library),
        s_in(&c.entry_ref),
        c.ready,
        s_in(&c.status),
        s_in(&c.effective_status)
    )];
    if let Some(l) = &c.active_lease {
        let rem = c.lease_ttl_remaining_secs.unwrap_or(0);
        lines.push(format!(
            "  lease: worker={} ttl_remaining={}s",
            s_in(&l.worker_id),
            rem
        ));
    }
    if !c.unresolved_blocked_by.is_empty() {
        let items: Vec<String> = c.unresolved_blocked_by.iter().map(|s| s_in(s)).collect();
        lines.push(format!("  unresolved blocked_by: {}", items.join(", ")));
    }
    if !c.unresolved_depends_on.is_empty() {
        let items: Vec<String> = c.unresolved_depends_on.iter().map(|s| s_in(s)).collect();
        lines.push(format!("  unresolved depends_on: {}", items.join(", ")));
    }
    if !c.missing_gates.is_empty() {
        let items: Vec<String> = c.missing_gates.iter().map(|s| s_in(s)).collect();
        lines.push(format!("  missing gates: {}", items.join(", ")));
    }
    if let Some(aw) = &c.parked_awaiting {
        let ret = c.retest_after.as_deref().unwrap_or("undated");
        lines.push(format!(
            "  parked: awaiting='{}' retest_after={}",
            s_in(aw),
            s_in(ret)
        ));
    } else if let Some(ret) = &c.retest_after {
        lines.push(format!("  retest_after: {}", s_in(ret)));
    }
    for r in &c.reasons {
        lines.push(format!("  reason: {}", s_in(r)));
    }
    lines.join("\n")
}

pub fn render_queue_review_queue_text(r: &QueueReviewQueueOutcome) -> String {
    render_queue_review_queue_text_styled(r, false)
}

pub(crate) fn render_queue_review_queue_text_styled(
    r: &QueueReviewQueueOutcome,
    color: bool,
) -> String {
    let mut lines = vec![format!("[{}] review_queue: {}", s_in(&r.library), r.total)];
    for item in &r.items {
        let prio = s_in(item.priority.as_deref().unwrap_or("-"));
        let lease_tag = item
            .lease
            .as_ref()
            .map(|l| format!(" [leased:{}]", s_in(&l.worker_id)))
            .unwrap_or_default();
        let blocked_tag = if item.blocked { " [blocked]" } else { "" };
        lines.push(format!(
            "  {} (prio={prio}, status={}){lease_tag}{blocked_tag} — {}",
            s_in(&item.entry_ref),
            styled_status_label(&item.disk_status, color),
            s_in(&item.title)
        ));
    }
    lines.join("\n")
}

pub(crate) fn format_epoch_ns_utc_date(ns: i64) -> Option<String> {
    if ns <= 0 {
        return None;
    }
    let days = ns.div_euclid(86_400_000_000_000) + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    Some(format!("mtime:{year:04}-{m:02}-{d:02}"))
}

pub fn render_queue_oldest_text(o: &QueueOldestOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] oldest ready: {}",
        s_in(&o.library),
        o.total_ready
    )];
    for entry in &o.items {
        let prio = s_in(entry.item.priority.as_deref().unwrap_or("-"));
        let age = entry
            .created_at
            .clone()
            .or_else(|| format_epoch_ns_utc_date(entry.mtime_ns))
            .unwrap_or_else(|| "mtime".to_owned());
        lines.push(format!(
            "  {} (age={}, prio={prio}) — {}",
            s_in(&entry.item.entry_ref),
            s_in(&age),
            s_in(&entry.item.title)
        ));
    }
    lines.join("\n")
}

pub fn render_queue_retest_due_text(r: &QueueRetestDueOutcome) -> String {
    let mut lines = vec![format!("[{}] retest_due: {}", s_in(&r.library), r.total)];
    for entry in &r.items {
        let aw = s_in(entry.parked_awaiting.as_deref().unwrap_or("-"));
        let ret = s_in(entry.retest_after.as_deref().unwrap_or("undated"));
        lines.push(format!(
            "  {} (retest_after={ret}, awaiting='{aw}') — {}",
            s_in(&entry.item.entry_ref),
            s_in(&entry.item.title)
        ));
    }
    lines.join("\n")
}

pub fn render_queue_asks_text(a: &QueueAsksOutcome) -> String {
    let mut lines = vec![format!("[{}] asks: {}", s_in(&a.library), a.total)];
    for item in &a.items {
        let who = s_in(item.ask.for_actor.as_deref().unwrap_or("-"));
        let kind = s_in(item.ask.kind.as_deref().unwrap_or("-"));
        lines.push(format!(
            "  {} (for={who}, kind={kind}, status={}) — {}",
            s_in(&item.entry_ref),
            s_in(&item.status),
            s_in(&item.title)
        ));
    }
    if a.total > a.items.len() {
        lines.push(format!(
            "  ... (+{} more; pass --limit 0 for all)",
            a.total - a.items.len()
        ));
    }
    lines.join("\n")
}

pub fn render_queue_pull_next_text(p: &QueuePullNextOutcome) -> String {
    match (&p.item, &p.lease) {
        (Some(item), Some(lease)) => {
            let mut out = format!(
                "[{}] pulled {} (worker={}, {}, {}) — {}",
                s_in(&p.library),
                s_in(&item.entry_ref),
                s_in(&lease.worker_id),
                format_lease_expiry(lease.expires_at),
                lease.scope.label(),
                s_in(&item.title)
            );
            append_warnings_text(&mut out, &p.warnings);
            if let Some(orient) = p.orient.as_deref() {
                out.push_str("\n\n");
                out.push_str(&crate::render::orient::render_orient_text(
                    orient,
                    crate::render::RenderView::default(),
                ));
            }
            out
        }
        _ => format!(
            "[{}] pull-next: queue empty (0 ready items)",
            s_in(&p.library)
        ),
    }
}

pub fn render_queue_review_text(r: &QueueReviewOutcome) -> String {
    format!(
        "[{}] {}:{} reviewed ({}, {} -> {}, meta={})",
        s_in(&r.library),
        s_in(&r.kb),
        s_in(&r.id),
        r.verdict.as_str(),
        s_in(&r.from_status),
        s_in(&r.to_status),
        s_in(&r.review_id)
    )
}

const MAX_AWAITING_TEXT_CHARS: usize = 80;

fn compact_awaiting(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_AWAITING_TEXT_CHARS {
        s_in(&collapsed)
    } else {
        let prefix: String = collapsed
            .chars()
            .take(MAX_AWAITING_TEXT_CHARS.saturating_sub(3))
            .collect();
        format!("{}...", s_in(&prefix))
    }
}

fn format_parked_tag(item: &fes2_model::QueueItem) -> String {
    if !item.parked && item.parked_awaiting.is_none() {
        return String::new();
    }
    let awaiting = item.parked_awaiting.as_deref().map(compact_awaiting);
    let retest = item.retest_after.as_deref().map(s_in);
    match (awaiting.as_deref(), retest.as_deref()) {
        (Some(aw), Some(ret)) => format!(" [parked] (awaiting={aw}, retest={ret})"),
        (Some(aw), None) => format!(" [parked] (awaiting={aw})"),
        (None, Some(ret)) => format!(" [parked] (retest={ret})"),
        (None, None) => " [parked]".to_owned(),
    }
}

/// Counts leases by where they are recorded, or returns `None` when there are none.
pub(crate) fn summarize_lease_scopes(leases: &[LeaseRecord]) -> Option<String> {
    let parts: Vec<String> = [LeaseScope::LocalCache, LeaseScope::Durable]
        .into_iter()
        .filter_map(|scope| {
            let n = leases.iter().filter(|l| l.scope == scope).count();
            (n > 0).then(|| format!("{n} in {}", scope.label()))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

pub(crate) fn append_warnings_text(out: &mut String, warnings: &[String]) {
    for warning in warnings {
        out.push_str("\n  warning: ");
        out.push_str(&s_in(warning));
    }
}

pub fn render_queue_board_text(b: &QueueBoardOutcome) -> String {
    render_queue_board_text_styled(b, false)
}

pub(crate) fn render_queue_board_text_styled(b: &QueueBoardOutcome, color: bool) -> String {
    let mut lines = vec![format!(
        "[{}] queue board: ready={} proposed={} active_leases={}",
        s_in(&b.library),
        b.ready_count,
        b.proposed_count,
        b.active_leases.len()
    )];
    if let Some(scopes) = summarize_lease_scopes(&b.active_leases) {
        lines.push(format!("  leases: {scopes}"));
    }
    for warning in &b.warnings {
        lines.push(format!("  warning: {}", s_in(warning)));
    }
    for (lane, items) in b.ordered_lanes() {
        let total = b.lane_totals.get(lane).copied().unwrap_or(items.len());
        lines.push(format!("  [{}] ({total})", s_in(lane)));
        if b.summary {
            continue;
        }
        for item in items {
            let prio = s_in(item.priority.as_deref().unwrap_or("-"));
            let lease_tag = item
                .lease
                .as_ref()
                .map(|l| format!(" [leased:{}]", s_in(&l.worker_id)))
                .unwrap_or_default();
            let blocked_tag = if item.blocked { " [blocked]" } else { "" };
            let parked_tag = format_parked_tag(item);
            lines.push(format!(
                "    - {} (prio={prio}, disk={}){lease_tag}{blocked_tag}{parked_tag} — {}",
                s_in(&item.entry_ref),
                styled_status_label(&item.disk_status, color),
                s_in(&item.title)
            ));
        }
        if total > items.len() {
            lines.push(format!(
                "    ... (+{} more; pass --limit 0 for all)",
                total - items.len()
            ));
        }
    }
    lines.join("\n")
}

pub fn render_queue_ready_text(r: &QueueReadyOutcome) -> String {
    render_queue_ready_text_styled(r, false)
}

pub(crate) fn render_queue_ready_text_styled(r: &QueueReadyOutcome, color: bool) -> String {
    let mut lines = vec![format!("[{}] ready: {}", s_in(&r.library), r.total_ready)];
    for item in &r.items {
        let prio = s_in(item.priority.as_deref().unwrap_or("-"));
        lines.push(format!(
            "  {} (prio={prio}, status={}) — {}",
            s_in(&item.entry_ref),
            styled_status_label(&item.disk_status, color),
            s_in(&item.title)
        ));
    }
    lines.extend(graph_truncated_note(r.graph_truncated));
    lines.extend(skipped_files_note(&r.skipped_files));
    lines.join("\n")
}

pub fn render_lease_text(l: &LeaseOutcome) -> String {
    if let Some(rec) = &l.lease {
        let mut out = format!(
            "[{}] {}:{} {} (worker={}, {}, {})",
            s_in(&l.library),
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.action),
            s_in(&rec.worker_id),
            format_lease_expiry(rec.expires_at),
            rec.scope.label()
        );
        append_warnings_text(&mut out, &l.warnings);
        out
    } else {
        format!(
            "[{}] {}:{} {}",
            s_in(&l.library),
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.action)
        )
    }
}

pub fn render_queue_pulse_text(p: &QueuePulseOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] pulse: active_leases={} proposed={} recent_meta={}",
        s_in(&p.library),
        p.active_leases.len(),
        p.proposed.len(),
        p.recent_meta.len()
    )];
    for l in &p.active_leases {
        lines.push(format!(
            "  lease: {}:{} worker={} {}",
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.worker_id),
            format_lease_expiry(l.expires_at)
        ));
    }
    for item in &p.proposed {
        lines.push(format!(
            "  proposed: {} — {}",
            s_in(&item.entry_ref),
            s_in(&item.title)
        ));
    }
    for ev in &p.recent_meta {
        lines.push(format!(
            "  meta: {} [{}] ({}) {}",
            s_in(&ev.entry_ref),
            ev.record.kind.as_str(),
            s_in(&ev.record.author),
            s_in(&ev.record.note)
        ));
    }
    lines.join("\n")
}

pub fn render_commit_text(c: &CommitOutcome) -> String {
    if c.commit_sha.is_none() && !c.dry_run {
        return format!("[{}] commit noop (nothing to commit)", s_in(&c.library));
    }
    let sha = s_in(c.commit_sha.as_deref().unwrap_or("dry-run"));
    let paths: Vec<String> = c.committed_paths.iter().map(|p| s_in(p)).collect();
    format!(
        "[{}] commit {} ({} paths): {}",
        s_in(&c.library),
        sha,
        c.committed_paths.len(),
        paths.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::render_queue_board_text;
    use fes2_model::{EpistemicState, QueueBoardOutcome, QueueItem};
    use std::collections::BTreeMap;

    #[test]
    fn board_text_renders_declared_lane_order_and_parked_badge() {
        let parked_item = QueueItem {
            entry_ref: "sw:t-1".to_owned(),
            kb: "sw".to_owned(),
            id: "t-1".to_owned(),
            title: "Waiting on key".to_owned(),
            entry_type: "backlog_item".to_owned(),
            disk_status: "accepted".to_owned(),
            effective_status: "accepted".to_owned(),
            priority: Some("high".to_owned()),
            rank: Some(1.0),
            blocked_by: Vec::new(),
            depends_on: Vec::new(),
            blocked: false,
            parked: true,
            parked_awaiting: Some("ops".to_owned()),
            retest_after: Some("2026-12-20".to_owned()),
            lease: None,
            epistemic_state: EpistemicState::Unverified,
            content_hash: None,
        };
        let mut lanes = BTreeMap::new();
        lanes.insert("Proposed".to_owned(), Vec::new());
        lanes.insert("Ready".to_owned(), vec![parked_item]);
        lanes.insert("In Progress".to_owned(), Vec::new());
        lanes.insert("Review".to_owned(), Vec::new());
        lanes.insert("Done".to_owned(), Vec::new());
        let board = QueueBoardOutcome {
            library: "sw".to_owned(),
            lane_order: vec![
                "Proposed".to_owned(),
                "Ready".to_owned(),
                "In Progress".to_owned(),
                "Review".to_owned(),
                "Done".to_owned(),
            ],
            lanes,
            lane_totals: BTreeMap::new(),
            summary: false,
            active_leases: Vec::new(),
            ready_count: 0,
            proposed_count: 0,
            warnings: Vec::new(),
        };
        let rendered = render_queue_board_text(&board);
        let p_prop = rendered.find("[Proposed]").unwrap_or(usize::MAX);
        let p_ready = rendered.find("[Ready]").unwrap_or(usize::MAX);
        let p_prog = rendered.find("[In Progress]").unwrap_or(usize::MAX);
        let p_rev = rendered.find("[Review]").unwrap_or(usize::MAX);
        let p_done = rendered.find("[Done]").unwrap_or(usize::MAX);
        assert!(p_prop < p_ready && p_ready < p_prog && p_prog < p_rev && p_rev < p_done);
        assert!(rendered.contains("[parked]"), "{rendered}");
        assert!(rendered.contains("awaiting=ops"), "{rendered}");
        assert!(rendered.contains("retest=2026-12-20"), "{rendered}");
    }
}
