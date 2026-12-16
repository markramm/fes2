use fes2_model::{
    CommitOutcome, LeaseOutcome, QueueAsksOutcome, QueueBoardOutcome, QueueCheckReadyOutcome,
    QueueOldestOutcome, QueuePullNextOutcome, QueuePulseOutcome, QueueReadyOutcome,
    QueueRetestDueOutcome, QueueReviewOutcome, QueueReviewQueueOutcome,
};

pub fn render_queue_check_ready_text(c: &QueueCheckReadyOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {} ready={} (status={}, effective={})",
        c.library, c.entry_ref, c.ready, c.status, c.effective_status
    )];
    if let Some(l) = &c.active_lease {
        let rem = c.lease_ttl_remaining_secs.unwrap_or(0);
        lines.push(format!(
            "  lease: worker={} ttl_remaining={}s",
            l.worker_id, rem
        ));
    }
    if !c.unresolved_blocked_by.is_empty() {
        lines.push(format!(
            "  unresolved blocked_by: {}",
            c.unresolved_blocked_by.join(", ")
        ));
    }
    if !c.unresolved_depends_on.is_empty() {
        lines.push(format!(
            "  unresolved depends_on: {}",
            c.unresolved_depends_on.join(", ")
        ));
    }
    if !c.missing_gates.is_empty() {
        lines.push(format!("  missing gates: {}", c.missing_gates.join(", ")));
    }
    if let Some(aw) = &c.parked_awaiting {
        let ret = c.retest_after.as_deref().unwrap_or("undated");
        lines.push(format!("  parked: awaiting='{aw}' retest_after={ret}"));
    }
    for r in &c.reasons {
        lines.push(format!("  reason: {r}"));
    }
    lines.join("\n")
}

pub fn render_queue_review_queue_text(r: &QueueReviewQueueOutcome) -> String {
    let mut lines = vec![format!("[{}] review_queue: {}", r.library, r.total)];
    for item in &r.items {
        let prio = item.priority.as_deref().unwrap_or("-");
        let lease_tag = item
            .lease
            .as_ref()
            .map(|l| format!(" [leased:{}]", l.worker_id))
            .unwrap_or_default();
        let blocked_tag = if item.blocked { " [blocked]" } else { "" };
        lines.push(format!(
            "  {} (prio={prio}, status={}){lease_tag}{blocked_tag} — {}",
            item.entry_ref, item.disk_status, item.title
        ));
    }
    lines.join("\n")
}

fn format_epoch_ns_utc_date(ns: i64) -> Option<String> {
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
    let mut lines = vec![format!("[{}] oldest ready: {}", o.library, o.total_ready)];
    for entry in &o.items {
        let prio = entry.item.priority.as_deref().unwrap_or("-");
        let age = entry
            .created_at
            .clone()
            .or_else(|| format_epoch_ns_utc_date(entry.mtime_ns))
            .unwrap_or_else(|| "mtime".to_owned());
        lines.push(format!(
            "  {} (age={age}, prio={prio}) — {}",
            entry.item.entry_ref, entry.item.title
        ));
    }
    lines.join("\n")
}

pub fn render_queue_retest_due_text(r: &QueueRetestDueOutcome) -> String {
    let mut lines = vec![format!("[{}] retest_due: {}", r.library, r.total)];
    for entry in &r.items {
        let aw = entry.parked_awaiting.as_deref().unwrap_or("-");
        let ret = entry.retest_after.as_deref().unwrap_or("undated");
        lines.push(format!(
            "  {} (retest_after={ret}, awaiting='{aw}') — {}",
            entry.item.entry_ref, entry.item.title
        ));
    }
    lines.join("\n")
}

pub fn render_queue_asks_text(a: &QueueAsksOutcome) -> String {
    let mut lines = vec![format!("[{}] asks: {}", a.library, a.total)];
    for item in &a.items {
        let who = item.ask.for_actor.as_deref().unwrap_or("-");
        let kind = item.ask.kind.as_deref().unwrap_or("-");
        lines.push(format!(
            "  {} (for={who}, kind={kind}, status={}) — {}",
            item.entry_ref, item.status, item.title
        ));
    }
    lines.join("\n")
}

pub fn render_queue_pull_next_text(p: &QueuePullNextOutcome) -> String {
    match (&p.item, &p.lease) {
        (Some(item), Some(lease)) => format!(
            "[{}] pulled {} (worker={}, expires={}) — {}",
            p.library, item.entry_ref, lease.worker_id, lease.expires_at, item.title
        ),
        _ => format!("[{}] pull-next: queue empty (0 ready items)", p.library),
    }
}

pub fn render_queue_review_text(r: &QueueReviewOutcome) -> String {
    format!(
        "[{}] {}:{} reviewed ({}, {} -> {}, meta={})",
        r.library,
        r.kb,
        r.id,
        r.verdict.as_str(),
        r.from_status,
        r.to_status,
        r.review_id
    )
}

pub fn render_queue_board_text(b: &QueueBoardOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] queue board: ready={} proposed={} active_leases={}",
        b.library,
        b.ready_count,
        b.proposed_count,
        b.active_leases.len()
    )];
    for (lane, items) in &b.lanes {
        lines.push(format!("  [{lane}] ({})", items.len()));
        for item in items {
            let prio = item.priority.as_deref().unwrap_or("-");
            let lease_tag = item
                .lease
                .as_ref()
                .map(|l| format!(" [leased:{}]", l.worker_id))
                .unwrap_or_default();
            let blocked_tag = if item.blocked { " [blocked]" } else { "" };
            lines.push(format!(
                "    - {} (prio={prio}, disk={}){lease_tag}{blocked_tag} — {}",
                item.entry_ref, item.disk_status, item.title
            ));
        }
    }
    lines.join("\n")
}

pub fn render_queue_ready_text(r: &QueueReadyOutcome) -> String {
    let mut lines = vec![format!("[{}] ready: {}", r.library, r.total_ready)];
    for item in &r.items {
        let prio = item.priority.as_deref().unwrap_or("-");
        lines.push(format!(
            "  {} (prio={prio}, status={}) — {}",
            item.entry_ref, item.disk_status, item.title
        ));
    }
    lines.join("\n")
}

pub fn render_lease_text(l: &LeaseOutcome) -> String {
    if let Some(rec) = &l.lease {
        format!(
            "[{}] {}:{} {} (worker={}, expires={})",
            l.library, l.kb, l.id, l.action, rec.worker_id, rec.expires_at
        )
    } else {
        format!("[{}] {}:{} {}", l.library, l.kb, l.id, l.action)
    }
}

pub fn render_queue_pulse_text(p: &QueuePulseOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] pulse: active_leases={} proposed={} recent_meta={}",
        p.library,
        p.active_leases.len(),
        p.proposed.len(),
        p.recent_meta.len()
    )];
    for l in &p.active_leases {
        lines.push(format!(
            "  lease: {}:{} worker={} expires={}",
            l.kb, l.id, l.worker_id, l.expires_at
        ));
    }
    for item in &p.proposed {
        lines.push(format!("  proposed: {} — {}", item.entry_ref, item.title));
    }
    for ev in &p.recent_meta {
        lines.push(format!(
            "  meta: {} [{}] ({}) {}",
            ev.entry_ref,
            ev.record.kind.as_str(),
            ev.record.author,
            ev.record.note
        ));
    }
    lines.join("\n")
}

pub fn render_commit_text(c: &CommitOutcome) -> String {
    if c.commit_sha.is_none() && !c.dry_run {
        return format!("[{}] commit noop (nothing to commit)", c.library);
    }
    let sha = c.commit_sha.as_deref().unwrap_or("dry-run");
    format!(
        "[{}] commit {} ({} paths): {}",
        c.library,
        sha,
        c.committed_paths.len(),
        c.committed_paths.join(", ")
    )
}
