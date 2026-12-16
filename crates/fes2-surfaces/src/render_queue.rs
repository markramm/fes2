use fes2_model::{
    CommitOutcome, LeaseOutcome, QueueBoardOutcome, QueuePulseOutcome, QueueReadyOutcome,
};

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
