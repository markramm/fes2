//! Markdown output for queue and lease outcomes.

use crate::render::markdown::esc_cell;
use crate::render::outline::{graph_truncated_note, skipped_files_note};
use crate::render::queue::format_epoch_ns_utc_date;
use crate::render::queue::summarize_lease_scopes;
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use crate::render::style::format_lease_expiry;
use fes2_model::{
    LeaseOutcome, LeaseRecord, QueueAsksOutcome, QueueBoardOutcome, QueueCheckReadyOutcome,
    QueueItem, QueueOldestOutcome, QueuePullNextOutcome, QueuePulseOutcome, QueueReadyOutcome,
    QueueRetestDueOutcome, QueueReviewOutcome, QueueReviewQueueOutcome,
};

pub(crate) fn render_queue_board_markdown(b: &QueueBoardOutcome) -> String {
    let mut lines = vec![
        format!("## Queue Board (`{}`)", s_in(&b.library)),
        String::new(),
        format!(
            "- Ready: {} | Proposed: {} | Active leases: {}",
            b.ready_count,
            b.proposed_count,
            b.active_leases.len()
        ),
    ];
    if let Some(scopes) = summarize_lease_scopes(&b.active_leases) {
        lines.push(format!("- Leases: {scopes}"));
    }
    append_warning_bullets(&mut lines, &b.warnings);
    lines.push(String::new());
    if b.summary {
        lines.push("| Lane | Count |".to_owned());
        lines.push("| --- | ---: |".to_owned());
        for (lane, items) in b.ordered_lanes() {
            let total = b.lane_totals.get(lane).copied().unwrap_or(items.len());
            lines.push(format!("| {} | {} |", esc_cell(lane), total));
        }
        return lines.join("\n");
    }
    lines.push("| Lane | Ref | Priority | Status | Flags | Title |".to_owned());
    lines.push("| --- | --- | --- | --- | --- | --- |".to_owned());
    let mut truncated_notes = Vec::new();
    for (lane, items) in b.ordered_lanes() {
        let total = b.lane_totals.get(lane).copied().unwrap_or(items.len());
        for item in items {
            let flags = format_queue_item_flags(item);
            lines.push(format!(
                "| {} | `{}` | {} | {} | {} | {} |",
                esc_cell(lane),
                esc_cell(&item.entry_ref),
                esc_cell(item.priority.as_deref().unwrap_or("-")),
                esc_cell(&item.disk_status),
                esc_cell(&flags),
                esc_cell(&item.title)
            ));
        }
        if total > items.len() {
            truncated_notes.push(format!(
                "- `{}`: +{} more (pass `--limit 0` for all)",
                s_in(lane),
                total - items.len()
            ));
        }
    }
    if !truncated_notes.is_empty() {
        lines.push(String::new());
        lines.extend(truncated_notes);
    }
    lines.join("\n")
}

pub(crate) fn render_queue_ready_markdown(r: &QueueReadyOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Ready Queue (`{}`, total={})",
            s_in(&r.library),
            r.total_ready
        ),
        String::new(),
    ];
    let notes = [
        graph_truncated_note(r.graph_truncated),
        skipped_files_note(&r.skipped_files),
    ];
    for note in notes.into_iter().flatten() {
        lines.push(format!("- {note}"));
        lines.push(String::new());
    }
    if r.items.is_empty() {
        lines.push("_No ready items._".to_owned());
        return lines.join("\n");
    }
    lines.push("| Ref | Priority | Status | Lease | Title |".to_owned());
    lines.push("| --- | --- | --- | --- | --- |".to_owned());
    for item in &r.items {
        let lease_cell = format_lease_short(item.lease.as_ref());
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} |",
            esc_cell(&item.entry_ref),
            esc_cell(item.priority.as_deref().unwrap_or("-")),
            esc_cell(&item.disk_status),
            esc_cell(&lease_cell),
            esc_cell(&item.title)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_check_ready_markdown(c: &QueueCheckReadyOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Ready Check: `{}` (`{}`)",
            s_in(&c.entry_ref),
            s_in(&c.library)
        ),
        String::new(),
        format!(
            "- Ready: `{}` | Status: `{}` | Effective: `{}`",
            c.ready,
            s_in(&c.status),
            s_in(&c.effective_status)
        ),
    ];
    if let Some(l) = &c.active_lease {
        let rem = c.lease_ttl_remaining_secs.unwrap_or(0);
        let run_part = l
            .run_id
            .as_deref()
            .map(|r| format!(" | Run: `{}`", s_in(r)))
            .unwrap_or_default();
        lines.push(format!(
            "- Lease: worker `{}`{run_part} | TTL remaining: `{rem}s`",
            s_in(&l.worker_id)
        ));
    }
    if !c.unresolved_blocked_by.is_empty() {
        let items: Vec<String> = c
            .unresolved_blocked_by
            .iter()
            .map(|s| format!("`{}`", s_in(s)))
            .collect();
        lines.push(format!("- Unresolved `blocked_by`: {}", items.join(", ")));
    }
    if !c.unresolved_depends_on.is_empty() {
        let items: Vec<String> = c
            .unresolved_depends_on
            .iter()
            .map(|s| format!("`{}`", s_in(s)))
            .collect();
        lines.push(format!("- Unresolved `depends_on`: {}", items.join(", ")));
    }
    if !c.missing_gates.is_empty() {
        let items: Vec<String> = c
            .missing_gates
            .iter()
            .map(|s| format!("`{}`", s_in(s)))
            .collect();
        lines.push(format!("- Missing gates: {}", items.join(", ")));
    }
    if let Some(aw) = &c.parked_awaiting {
        let ret = c.retest_after.as_deref().unwrap_or("undated");
        lines.push(format!(
            "- Parked: awaiting `{}` | retest_after: `{}`",
            s_in(aw),
            s_in(ret)
        ));
    } else if let Some(ret) = &c.retest_after {
        lines.push(format!("- Retest after: `{}`", s_in(ret)));
    }
    for r in &c.reasons {
        lines.push(format!("- Reason: {}", s_in(r)));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_review_queue_markdown(r: &QueueReviewQueueOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Review Queue (`{}`, total={})",
            s_in(&r.library),
            r.total
        ),
        String::new(),
    ];
    if r.items.is_empty() {
        lines.push("_No items awaiting review._".to_owned());
        return lines.join("\n");
    }
    lines.push("| Ref | Priority | Status | Lease | Blocked | Title |".to_owned());
    lines.push("| --- | --- | --- | --- | --- | --- |".to_owned());
    for item in &r.items {
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} | {} |",
            esc_cell(&item.entry_ref),
            esc_cell(item.priority.as_deref().unwrap_or("-")),
            esc_cell(&item.disk_status),
            esc_cell(&format_lease_short(item.lease.as_ref())),
            item.blocked,
            esc_cell(&item.title)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_oldest_markdown(o: &QueueOldestOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Oldest Ready Items (`{}`, total={})",
            s_in(&o.library),
            o.total_ready
        ),
        String::new(),
    ];
    if o.items.is_empty() {
        lines.push("_No ready items._".to_owned());
        return lines.join("\n");
    }
    lines.push("| Ref | Age | Priority | Status | Title |".to_owned());
    lines.push("| --- | --- | --- | --- | --- |".to_owned());
    for entry in &o.items {
        let age = entry
            .created_at
            .clone()
            .or_else(|| format_epoch_ns_utc_date(entry.mtime_ns))
            .unwrap_or_else(|| "mtime".to_owned());
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} |",
            esc_cell(&entry.item.entry_ref),
            esc_cell(&age),
            esc_cell(entry.item.priority.as_deref().unwrap_or("-")),
            esc_cell(&entry.item.disk_status),
            esc_cell(&entry.item.title)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_retest_due_markdown(r: &QueueRetestDueOutcome) -> String {
    let mut lines = vec![
        format!("## Retest Due (`{}`, total={})", s_in(&r.library), r.total),
        String::new(),
    ];
    if r.items.is_empty() {
        lines.push("_No items due for retest._".to_owned());
        return lines.join("\n");
    }
    lines.push("| Ref | Retest After | Awaiting | Title |".to_owned());
    lines.push("| --- | --- | --- | --- |".to_owned());
    for entry in &r.items {
        lines.push(format!(
            "| `{}` | {} | {} | {} |",
            esc_cell(&entry.item.entry_ref),
            esc_cell(entry.retest_after.as_deref().unwrap_or("undated")),
            esc_cell(entry.parked_awaiting.as_deref().unwrap_or("-")),
            esc_cell(&entry.item.title)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_asks_markdown(a: &QueueAsksOutcome) -> String {
    let mut lines = vec![
        format!("## Open Asks (`{}`, total={})", s_in(&a.library), a.total),
        String::new(),
    ];
    if a.items.is_empty() {
        lines.push("_No open asks._".to_owned());
        return lines.join("\n");
    }
    lines.push("| Ref | For | Kind | Status | Title |".to_owned());
    lines.push("| --- | --- | --- | --- | --- |".to_owned());
    for item in &a.items {
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} |",
            esc_cell(&item.entry_ref),
            esc_cell(item.ask.for_actor.as_deref().unwrap_or("-")),
            esc_cell(item.ask.kind.as_deref().unwrap_or("-")),
            esc_cell(&item.status),
            esc_cell(&item.title)
        ));
    }
    if a.total > a.items.len() {
        lines.push(String::new());
        lines.push(format!(
            "_... (+{} more; pass `--limit 0` for all)_",
            a.total - a.items.len()
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_queue_pull_next_markdown(p: &QueuePullNextOutcome) -> String {
    let mut lines = vec![
        format!("## Pull Next (`{}`)", s_in(&p.library)),
        String::new(),
    ];
    match (&p.item, &p.lease) {
        (Some(item), Some(lease)) => {
            lines.push(format!(
                "- Claimed: `{}` — {}",
                s_in(&item.entry_ref),
                s_in(&item.title)
            ));
            lines.push(format!("- {}", format_lease_bullet(lease)));
            append_warning_bullets(&mut lines, &p.warnings);
            if let Some(orient) = p.orient.as_deref() {
                lines.push(String::new());
                lines.push(crate::render::orient::render_orient_text(
                    orient,
                    crate::render::RenderView::default(),
                ));
            }
        }
        _ => {
            lines.push("_Queue empty (0 ready items)._".to_owned());
        }
    }
    lines.join("\n")
}

pub(crate) fn render_queue_review_markdown(r: &QueueReviewOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Queue Review: `{}:{}` (`{}`)",
            s_in(&r.kb),
            s_in(&r.id),
            s_in(&r.library)
        ),
        String::new(),
        format!(
            "- Verdict: `{}` | Transition: `{}` -> `{}` | Meta: `{}`",
            r.verdict.as_str(),
            s_in(&r.from_status),
            s_in(&r.to_status),
            s_in(&r.review_id)
        ),
    ];
    if let Some(lease) = &r.lease {
        lines.push(format!("- {}", format_lease_bullet(lease)));
    }
    lines.join("\n")
}

pub(crate) fn render_lease_markdown(l: &LeaseOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Lease: `{}:{}` (`{}`)",
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.library)
        ),
        String::new(),
        format!("- Action: `{}`", s_in(&l.action)),
    ];
    if let Some(rec) = &l.lease {
        lines.push(format!("- {}", format_lease_bullet(rec)));
    }
    append_warning_bullets(&mut lines, &l.warnings);
    lines.join("\n")
}

pub(crate) fn render_queue_pulse_markdown(p: &QueuePulseOutcome) -> String {
    let mut lines = vec![
        format!("## Queue Pulse (`{}`)", s_in(&p.library)),
        String::new(),
        format!(
            "- Active leases: {} | Proposed: {} | Recent meta: {}",
            p.active_leases.len(),
            p.proposed.len(),
            p.recent_meta.len()
        ),
    ];
    if !p.active_leases.is_empty() {
        lines.push(String::new());
        lines.push("### Active Leases".to_owned());
        lines.push(String::new());
        lines.push("| Entry | Worker | Expires |".to_owned());
        lines.push("| --- | --- | --- |".to_owned());
        for l in &p.active_leases {
            let entry = format!("{}:{}", l.kb, l.id);
            lines.push(format!(
                "| `{}` | `{}` | {} |",
                esc_cell(&entry),
                esc_cell(&l.worker_id),
                esc_cell(&format_lease_expiry(l.expires_at))
            ));
        }
    }
    if !p.proposed.is_empty() {
        lines.push(String::new());
        lines.push("### Proposed".to_owned());
        lines.push(String::new());
        lines.push("| Ref | Priority | Title |".to_owned());
        lines.push("| --- | --- | --- |".to_owned());
        for item in &p.proposed {
            lines.push(format!(
                "| `{}` | {} | {} |",
                esc_cell(&item.entry_ref),
                esc_cell(item.priority.as_deref().unwrap_or("-")),
                esc_cell(&item.title)
            ));
        }
    }
    if !p.recent_meta.is_empty() {
        lines.push(String::new());
        lines.push("### Recent Meta".to_owned());
        lines.push(String::new());
        lines.push("| Entry | Kind | Author | Note |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for ev in &p.recent_meta {
            lines.push(format!(
                "| `{}` | `{}` | {} | {} |",
                esc_cell(&ev.entry_ref),
                ev.record.kind.as_str(),
                esc_cell(&ev.record.author),
                esc_cell(&ev.record.note)
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn append_warning_bullets(lines: &mut Vec<String>, warnings: &[String]) {
    for warning in warnings {
        lines.push(format!("- Warning: {}", s_in(warning)));
    }
}

pub(crate) fn format_lease_bullet(lease: &LeaseRecord) -> String {
    let run_part = lease
        .run_id
        .as_deref()
        .map(|r| format!(" | Run: `{}`", s_in(r)))
        .unwrap_or_default();
    format!(
        "Lease: `{}:{}` | Worker: `{}`{run_part} | {} | {}",
        s_in(&lease.kb),
        s_in(&lease.id),
        s_in(&lease.worker_id),
        format_lease_expiry(lease.expires_at),
        lease.scope.label()
    )
}

fn format_lease_short(lease: Option<&LeaseRecord>) -> String {
    match lease {
        Some(l) => format!("leased:{}", l.worker_id),
        None => "-".to_owned(),
    }
}

fn format_queue_item_flags(item: &QueueItem) -> String {
    let mut parts = Vec::new();
    if let Some(l) = &item.lease {
        parts.push(format!("leased:{}", l.worker_id));
    }
    if item.blocked {
        parts.push("blocked".to_owned());
    }
    if item.parked || item.parked_awaiting.is_some() {
        let mut parked_details = Vec::new();
        if let Some(aw) = &item.parked_awaiting {
            parked_details.push(format!("awaiting={aw}"));
        }
        if let Some(ret) = &item.retest_after {
            parked_details.push(format!("retest={ret}"));
        }
        if parked_details.is_empty() {
            parts.push("parked".to_owned());
        } else {
            parts.push(format!("parked ({})", parked_details.join(", ")));
        }
    }
    if parts.is_empty() {
        "-".to_owned()
    } else {
        parts.join("; ")
    }
}
