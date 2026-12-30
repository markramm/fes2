//! Builds the short text in an MCP response's `content[0].text` for meta, neighbors, schema, lint
//! and queue outcomes.

use crate::mcp::summary::ep_label;
use crate::render::outline::{graph_truncated_note, skipped_files_note};
use crate::render::queue::{append_warnings_text, summarize_lease_scopes};
use crate::render::schema::render_schema_text;
use fes2_model::{
    LintOutcome, LintSeverity, MetaKind, MetaOutcome, MetaStaleDiffOutcome, NeighborsOutcome,
    Outcome, QueueBoardOutcome, QueueItem, QueueReadyOutcome, SchemaOutcome, VerificationStatus,
};
use std::collections::HashSet;

pub(crate) fn summarize_meta(m: &MetaOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} [{}] records={}",
        m.library,
        m.kb,
        m.id,
        ep_label(m.epistemic.state),
        m.records.len()
    )];
    for warn in &m.warnings {
        lines.push(format!("  warning: {warn}"));
    }
    let resolved_ids: HashSet<&str> = m
        .records
        .iter()
        .filter(|w| w.record.resolved)
        .filter_map(|w| w.record.supersedes.as_deref())
        .collect();
    for item in &m.records {
        let rec = &item.record;
        let is_contra_sweep = rec.kind == MetaKind::Sweep
            && rec.verdict.as_deref().is_some_and(|v| {
                matches!(
                    v.to_ascii_lowercase().as_str(),
                    "contradicts" | "falsifies" | "refutes"
                )
            });
        let status = match &item.verification_status {
            Some(VerificationStatus::Fresh) => " [FRESH]".to_owned(),
            Some(VerificationStatus::Stale { .. }) => " [STALE]".to_owned(),
            Some(VerificationStatus::Superseded { superseded_by }) => {
                format!(" [SUPERSEDED by {superseded_by}]")
            }
            None if rec.kind == MetaKind::Challenge || is_contra_sweep => {
                if rec.resolved
                    || resolved_ids.contains(rec.id.as_str())
                    || m.epistemic.open_challenges == 0
                {
                    " [RESOLVED]".to_owned()
                } else {
                    " [OPEN]".to_owned()
                }
            }
            None => String::new(),
        };
        let verdict = rec
            .verdict
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|v| format!(" verdict={v}"))
            .unwrap_or_default();
        let src = rec
            .source_ref
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| format!(" source={s}"))
            .unwrap_or_default();
        lines.push(format!(
            "  - {} {} {} ({}){}{}{}: {}",
            rec.id,
            rec.kind.as_str(),
            rec.target,
            rec.author,
            verdict,
            status,
            src,
            rec.note
        ));
        if let Some(diff) = &item.stale_diff {
            lines.push(format!(
                "    stale_diff [reason={}] prior={} current={}",
                diff.reason,
                diff.prior_hash,
                diff.current_hash.as_deref().unwrap_or("<removed>")
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn summarize_meta_stale_diff(m: &MetaStaleDiffOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} [{}] stale_diffs={}",
        m.library,
        m.kb,
        m.id,
        ep_label(m.epistemic.state),
        m.stale_count
    )];
    if m.diffs.is_empty() {
        lines.push("  (no stale verification anchors)".to_owned());
        return lines.join("\n");
    }
    for entry in &m.diffs {
        let src = entry
            .source_ref
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|s| format!(" source={s}"))
            .unwrap_or_default();
        lines.push(format!(
            "  - {} {} ({}) [{}]{}: {}",
            entry.record_id, entry.target, entry.author, entry.diff.reason, src, entry.note
        ));
        lines.push(format!(
            "    hashes: {} -> {}",
            entry.diff.prior_hash,
            entry.diff.current_hash.as_deref().unwrap_or("<removed>")
        ));
        if let Some(unified) = &entry.diff.unified_diff {
            for line in unified.trim_end().lines() {
                lines.push(format!("    {line}"));
            }
        } else if entry.diff.reason == "modified_beyond_excerpt" {
            lines.push(
                "    (change occurred beyond the 8 KiB anchored excerpt boundary)".to_owned(),
            );
        } else {
            if let Some(prior) = &entry.diff.prior_excerpt {
                lines.push(format!("    prior: {}", prior.trim()));
            }
            match &entry.diff.current_excerpt {
                Some(curr) => lines.push(format!("    current: {}", curr.trim())),
                None => lines.push("    current: <removed>".to_owned()),
            }
        }
    }
    lines.join("\n")
}

pub(crate) fn summarize_neighbors(n: &NeighborsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} edges={}",
        n.library,
        n.kb,
        n.id,
        n.edges.len()
    )];
    for e in &n.edges {
        let status = match e.epistemic_state {
            Some(state) => ep_label(state).to_owned(),
            None if !e.resolved && !e.candidate_kbs.is_empty() => format!(
                "missing in {}; exists in {}",
                e.kb,
                e.candidate_kbs.join(", ")
            ),
            None => "missing".to_owned(),
        };
        let hop_tag = if e.hop > 1 {
            format!(" [hop={} via={}]", e.hop, e.via.as_deref().unwrap_or("-"))
        } else {
            String::new()
        };
        let title_tag = e
            .title
            .as_deref()
            .filter(|t| !t.is_empty())
            .map(|t| format!(" — {t}"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} --{}--> {}:{} [{status}]{hop_tag}{title_tag}",
            e.direction, e.relation, e.kb, e.id
        ));
    }
    lines.join("\n")
}

pub(crate) fn summarize_schema(s: &SchemaOutcome) -> String {
    let mut lines = vec![format!("[{}] schema kbs={}", s.library, s.kbs.len())];
    for kb in &s.kbs {
        let tnames: Vec<&str> = kb.types.keys().map(String::as_str).collect();
        lines.push(format!("  {}: types=[{}]", kb.kb, tnames.join(", ")));
    }
    let detail = render_schema_text(s, false);
    for line in detail.lines().skip(1) {
        lines.push(line.to_owned());
    }
    lines.join("\n")
}

pub(crate) fn summarize_lint(l: &LintOutcome) -> String {
    let unreadable = if l.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = l.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] lint checked={} errors={} warnings={}{unreadable}",
        l.library, l.checked_entries, l.error_count, l.warning_count
    )];
    if l.broken_links.total > 0 || l.summary {
        lines.push(format!(
            "  broken_links: total={} (missing={}, unqualified_cross_kb={}, ambiguous_cross_kb={})",
            l.broken_links.total,
            l.broken_links.missing,
            l.broken_links.unqualified_cross_kb,
            l.broken_links.ambiguous_cross_kb
        ));
    }
    if l.summary {
        for (kb_name, kb_sum) in &l.per_kb {
            lines.push(format!(
                "  kb {kb_name}: checked={} errors={} warnings={} broken_links={}",
                kb_sum.checked_entries,
                kb_sum.error_count,
                kb_sum.warning_count,
                kb_sum.broken_links.total
            ));
        }
        return lines.join("\n");
    }
    for f in &l.findings {
        let sev = match f.severity {
            LintSeverity::Error => "ERROR",
            LintSeverity::Warning => "WARN",
        };
        let cls_tag = f
            .classification
            .map_or_else(String::new, |c| format!(" [{}]", c.as_str()));
        lines.push(format!(
            "  [{sev}] {} [{}]{cls_tag}: {}",
            f.path, f.rule, f.message
        ));
        if let Some(hint) = &f.hint {
            lines.push(format!("    hint: {hint}"));
        }
    }
    if l.truncated {
        lines.push(format!(
            "  ... (showing {} of {}, errors first; raise 'limit', narrow 'rules', or pass 'summary')",
            l.findings.len(),
            l.error_count + l.warning_count
        ));
    }
    if l.has_grouped_findings() {
        lines.push("  (grouped by type and field; 'ungrouped' lists every entry)".to_owned());
    }
    lines.join("\n")
}

pub(crate) fn summarize_queue_outcome(outcome: &Outcome) -> String {
    match outcome {
        Outcome::QueueBoard(b) => summarize_queue_board(b),
        Outcome::QueueReady(r) => summarize_queue_ready(r),
        Outcome::QueueCheckReady(c) => summarize_queue_check_ready(c),
        Outcome::QueueReviewQueue(r) => summarize_queue_review_queue(r),
        Outcome::QueueOldest(o) => summarize_queue_oldest(o),
        Outcome::QueueRetestDue(r) => summarize_queue_retest_due(r),
        Outcome::QueueAsks(a) => summarize_queue_asks(a),
        Outcome::QueuePullNext(p) => match (&p.item, &p.lease) {
            (Some(item), Some(lease)) => {
                let mut out = format!(
                    "[{}] pulled {} worker={} expires={} ({}) — {}",
                    p.library,
                    item.entry_ref,
                    lease.worker_id,
                    lease.expires_at,
                    lease.scope.label(),
                    item.title
                );
                append_warnings_text(&mut out, &p.warnings);
                out
            }
            _ => format!("[{}] pull_next: queue empty (0 ready items)", p.library),
        },
        Outcome::QueueReview(r) => format!(
            "[{}] {}:{} reviewed verdict={} ({} -> {}, meta={})",
            r.library,
            r.kb,
            r.id,
            r.verdict.as_str(),
            r.from_status,
            r.to_status,
            r.review_id
        ),
        Outcome::Lease(l) => match &l.lease {
            Some(rec) => {
                let mut out = format!(
                    "[{}] {}:{} {} worker={} expires={} ({})",
                    l.library,
                    l.kb,
                    l.id,
                    l.action,
                    rec.worker_id,
                    rec.expires_at,
                    rec.scope.label()
                );
                append_warnings_text(&mut out, &l.warnings);
                out
            }
            None => format!("[{}] {}:{} {}", l.library, l.kb, l.id, l.action),
        },
        Outcome::QueuePulse(p) => summarize_queue_pulse(p),
        Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::Meta(_)
        | Outcome::Claims(_)
        | Outcome::Changes(_)
        | Outcome::GitChanges(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => String::new(),
    }
}

fn summarize_queue_check_ready(c: &fes2_model::QueueCheckReadyOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {} ready={} (status={}, reasons={})",
        c.library,
        c.entry_ref,
        c.ready,
        c.status,
        c.reasons.len()
    )];
    for reason in &c.reasons {
        lines.push(format!("  - {reason}"));
    }
    lines.join("\n")
}

fn summarize_queue_review_queue(r: &fes2_model::QueueReviewQueueOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] review_queue={} showing={}",
        r.library,
        r.total,
        r.items.len()
    )];
    for item in &r.items {
        lines.push(format_queue_item_line(item));
    }
    lines.join("\n")
}

fn summarize_queue_oldest(o: &fes2_model::QueueOldestOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] oldest_ready={} showing={}",
        o.library,
        o.total_ready,
        o.items.len()
    )];
    for row in &o.items {
        let age = row
            .created_at
            .clone()
            .or_else(|| crate::render::queue::format_epoch_ns_utc_date(row.mtime_ns))
            .unwrap_or_else(|| "mtime".to_owned());
        lines.push(format!(
            "  {} (age={age}, status={}) — {}",
            row.item.entry_ref, row.item.disk_status, row.item.title
        ));
    }
    lines.join("\n")
}

fn summarize_queue_retest_due(r: &fes2_model::QueueRetestDueOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] retest_due={} showing={}",
        r.library,
        r.total,
        r.items.len()
    )];
    for row in &r.items {
        let due = row.retest_after.as_deref().unwrap_or("undated");
        lines.push(format!(
            "  {} (retest_after={due}, awaiting={}) — {}",
            row.item.entry_ref,
            row.parked_awaiting.as_deref().unwrap_or("-"),
            row.item.title
        ));
    }
    lines.join("\n")
}

fn summarize_queue_asks(a: &fes2_model::QueueAsksOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] asks={} showing={}",
        a.library,
        a.total,
        a.items.len()
    )];
    for item in &a.items {
        lines.push(format!(
            "  {} (for={}, kind={}, status={}) — {}",
            item.entry_ref,
            item.ask.for_actor.as_deref().unwrap_or("-"),
            item.ask.kind.as_deref().unwrap_or("-"),
            item.status,
            item.title
        ));
    }
    lines.join("\n")
}

fn summarize_queue_pulse(p: &fes2_model::QueuePulseOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] pulse: active_leases={} proposed={} recent_meta={}",
        p.library,
        p.active_leases.len(),
        p.proposed.len(),
        p.recent_meta.len()
    )];
    for lease in &p.active_leases {
        lines.push(format!(
            "  lease: {}:{} worker={} expires={}",
            lease.kb, lease.id, lease.worker_id, lease.expires_at
        ));
    }
    for ev in &p.recent_meta {
        lines.push(format!(
            "  meta: {} {} ({}): {}",
            ev.entry_ref,
            ev.record.kind.as_str(),
            ev.record.author,
            ev.record.note
        ));
    }
    lines.join("\n")
}

fn summarize_queue_board(b: &QueueBoardOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] queue board: ready={} proposed={} active_leases={} lanes={}",
        b.library,
        b.ready_count,
        b.proposed_count,
        b.active_leases.len(),
        b.lanes.len()
    )];
    if let Some(scopes) = summarize_lease_scopes(&b.active_leases) {
        lines.push(format!("  leases: {scopes}"));
    }
    for warning in &b.warnings {
        lines.push(format!("  warning: {warning}"));
    }
    for (lane, items) in b.ordered_lanes() {
        let total = b.lane_totals.get(lane).copied().unwrap_or(items.len());
        lines.push(format!("  lane {lane} ({total}):"));
        if !b.summary {
            for item in items {
                lines.push(format!("  {}", format_queue_item_line(item)));
            }
        }
    }
    lines.join("\n")
}

fn summarize_queue_ready(r: &QueueReadyOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] ready={} showing={}",
        r.library,
        r.total_ready,
        r.items.len()
    )];
    for item in &r.items {
        lines.push(format_queue_item_line(item));
    }
    lines.extend(graph_truncated_note(r.graph_truncated));
    lines.extend(skipped_files_note(&r.skipped_files));
    lines.join("\n")
}

fn format_queue_item_line(item: &QueueItem) -> String {
    let prio = item.priority.as_deref().unwrap_or("-");
    let lease_tag = item
        .lease
        .as_ref()
        .map(|l| format!(", lease={}", l.worker_id))
        .unwrap_or_default();
    format!(
        "  {} (prio={prio}, status={}{lease_tag}) — {}",
        item.entry_ref, item.disk_status, item.title
    )
}
