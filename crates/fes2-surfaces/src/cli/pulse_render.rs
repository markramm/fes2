//! Formats the `fes pulse` report for each output format, including the one-line status summary.

use crate::cli::args::OutputFormat;
use crate::cli::pulse::PulseReport;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::style::{format_lease_expiry, style_bold, style_green, style_red, style_yellow};

pub(crate) fn render_pulse_report(
    r: &PulseReport,
    format: OutputFormat,
    oneline: bool,
    color: bool,
) -> String {
    if oneline && matches!(format, OutputFormat::Text | OutputFormat::Agent) {
        return s_in(&render_pulse_oneline(r));
    }
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Jsonl => serde_json::to_string(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => fes2_model::yaml::to_string(r)
            .map(|s| s.trim_end_matches('\n').to_owned())
            .unwrap_or_else(|_| "---".to_owned()),
        OutputFormat::Ids => render_pulse_ids(r),
        OutputFormat::Markdown => s_ml(&render_pulse_markdown(r)),
        OutputFormat::Agent => s_ml(&render_pulse_agent(r)),
        OutputFormat::Text => {
            let out = render_pulse_text(r, color);
            if color {
                out
            } else {
                s_ml(&out)
            }
        }
    }
}

fn render_pulse_oneline(r: &PulseReport) -> String {
    let tier1 = r.asks_total + r.retest_due_total + r.lint_errors + r.flagged_leases.len();
    let status = if tier1 > 0 { "ATTENTION" } else { "CLEAR" };
    let flagged_suffix = if r.flagged_leases.is_empty() {
        String::new()
    } else {
        format!(" flagged_leases={}", r.flagged_leases.len())
    };
    format!(
        "[{}] {} kbs={} entries={} asks={} retest={} lint_err={} stale={} leases={}{flagged_suffix} ready={} review={}",
        s_in(&r.library),
        status,
        r.kb_count,
        r.total_entries,
        r.asks_total,
        r.retest_due_total,
        r.lint_errors,
        r.stale_count,
        r.active_leases.len(),
        r.ready_total,
        r.review_total
    )
}

fn render_pulse_ids(r: &PulseReport) -> String {
    let mut ids = Vec::new();
    for a in &r.asks {
        ids.push(s_in(&a.entry_ref));
    }
    for item in &r.ready {
        ids.push(s_in(&item.entry_ref));
    }
    ids.join("\n")
}

fn render_pulse_agent(r: &PulseReport) -> String {
    let mut lines = vec![render_pulse_oneline(r)];
    for ask in &r.asks {
        lines.push(format!(
            "ask ref={} for={} kind={} title={}",
            s_in(&ask.entry_ref),
            s_in(ask.ask.for_actor.as_deref().unwrap_or("-")),
            s_in(ask.ask.kind.as_deref().unwrap_or("-")),
            s_in(&ask.title)
        ));
    }
    for l in &r.flagged_leases {
        lines.push(format!(
            "flagged_lease ref={}:{} worker={} expires={} reasons={}",
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.worker_id),
            l.expires_at.to_rfc3339(),
            s_in(&l.reasons.join("; "))
        ));
    }
    for l in &r.active_leases {
        lines.push(format!(
            "lease ref={}:{} worker={} expires={}",
            s_in(&l.kb),
            s_in(&l.id),
            s_in(&l.worker_id),
            l.expires_at.to_rfc3339()
        ));
    }
    for item in &r.ready {
        lines.push(format!(
            "ready ref={} prio={} title={}",
            s_in(&item.entry_ref),
            s_in(item.priority.as_deref().unwrap_or("-")),
            s_in(&item.title)
        ));
    }
    for item in &r.review {
        lines.push(format!(
            "review ref={} prio={} title={}",
            s_in(&item.entry_ref),
            s_in(item.priority.as_deref().unwrap_or("-")),
            s_in(&item.title)
        ));
    }
    lines.join("\n")
}

fn render_pulse_text(r: &PulseReport, color: bool) -> String {
    let tier1 = r.asks_total + r.retest_due_total + r.lint_errors + r.flagged_leases.len();
    let badge = if tier1 > 0 {
        style_red(&format!("TIER-1 ATTENTION ({tier1})"), color)
    } else if r.stale_count > 0 || r.lint_warnings > 0 {
        style_yellow("OK WITH WARNINGS", color)
    } else {
        style_green("CLEAR", color)
    };
    let mut lines = vec![format!(
        "{} — {badge} (kbs={}, entries={})",
        style_bold(&s_in(&r.library), color),
        r.kb_count,
        r.total_entries
    )];
    let flagged_note = if r.flagged_leases.is_empty() {
        String::new()
    } else {
        format!(" flagged_leases={}", r.flagged_leases.len())
    };
    lines.push(format!(
        "  Tier 1: asks={} retest_due={} lint_errors={} stale={}{flagged_note}",
        r.asks_total, r.retest_due_total, r.lint_errors, r.stale_count
    ));
    lines.push(format!(
        "  Tier 2: ready={} review={} active_leases={}",
        r.ready_total,
        r.review_total,
        r.active_leases.len()
    ));
    for ask in &r.asks {
        lines.push(format!(
            "  [ASK]   {} (for={}) — {}",
            s_in(&ask.entry_ref),
            s_in(ask.ask.for_actor.as_deref().unwrap_or("-")),
            s_in(&ask.title)
        ));
    }
    for fl in &r.flagged_leases {
        lines.push(format!(
            "  [LEASE!] {}:{} worker={} — {}",
            s_in(&fl.kb),
            s_in(&fl.id),
            s_in(&fl.worker_id),
            s_in(&fl.reasons.join("; "))
        ));
    }
    for lease in &r.active_leases {
        lines.push(format!(
            "  [LEASE] {}:{} worker={} {}",
            s_in(&lease.kb),
            s_in(&lease.id),
            s_in(&lease.worker_id),
            format_lease_expiry(lease.expires_at)
        ));
    }
    for item in &r.ready {
        lines.push(format!(
            "  [READY] {} (prio={}) — {}",
            s_in(&item.entry_ref),
            s_in(item.priority.as_deref().unwrap_or("-")),
            s_in(&item.title)
        ));
    }
    for item in &r.review {
        lines.push(format!(
            "  [REVW]  {} (prio={}) — {}",
            s_in(&item.entry_ref),
            s_in(item.priority.as_deref().unwrap_or("-")),
            s_in(&item.title)
        ));
    }
    lines.join("\n")
}

fn render_pulse_markdown(r: &PulseReport) -> String {
    let mut lines = vec![
        format!("## Pulse (`{}`)", s_in(&r.library)),
        String::new(),
        format!(
            "- **Tier 1:** asks={}, retest_due={}, lint_errors={}, stale={}",
            r.asks_total, r.retest_due_total, r.lint_errors, r.stale_count
        ),
        format!(
            "- **Tier 2:** ready={}, review={}, active_leases={}",
            r.ready_total,
            r.review_total,
            r.active_leases.len()
        ),
    ];
    for ask in &r.asks {
        lines.push(format!(
            "- `[ASK]` `{}` — {}",
            s_in(&ask.entry_ref),
            s_in(&ask.title)
        ));
    }
    for item in &r.ready {
        lines.push(format!(
            "- `[READY]` `{}` — {}",
            s_in(&item.entry_ref),
            s_in(&item.title)
        ));
    }
    lines.join("\n")
}
