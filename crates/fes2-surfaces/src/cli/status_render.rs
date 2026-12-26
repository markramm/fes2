//! Output formatters (text, markdown, JSON, YAML, IDs) for `fes status`.

use crate::cli::args::OutputFormat;
use crate::cli::status::StatusReport;
use crate::render::markdown::esc_cell;
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::style::{
    format_lease_expiry, style_bold, style_cyan, style_dim, style_green, style_red, style_yellow,
};

pub(crate) fn render_status_report(r: &StatusReport, format: OutputFormat, color: bool) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Jsonl => serde_json::to_string(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => fes2_model::yaml::to_string(r)
            .map(|s| s.trim_end_matches('\n').to_owned())
            .unwrap_or_else(|_| "---".to_owned()),
        OutputFormat::Ids => r
            .kbs
            .iter()
            .map(|k| s_in(&k.kb))
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Markdown => s_ml(&render_status_markdown(r)),
        OutputFormat::Agent => s_ml(&render_status_text(r, false)),
        OutputFormat::Text => {
            let out = render_status_text(r, color);
            if color {
                out
            } else {
                s_ml(&out)
            }
        }
    }
}

fn render_status_text(r: &StatusReport, color: bool) -> String {
    let mut lines = Vec::new();
    let lib_name = style_bold(&s_in(&r.library), color);
    let src_tag = style_cyan(&s_in(&r.source_kind), color);
    lines.push(format!(
        "Library: {lib_name} [{src_tag}] — {}",
        s_in(&r.precedence_reason)
    ));
    let shadow_note = if r.shadowed_count > 0 {
        format!(
            " ({})",
            style_yellow(&format!("{} shadowed", r.shadowed_count), color)
        )
    } else {
        String::new()
    };
    lines.push(format!(
        "Config:  {}{shadow_note}",
        style_dim(&s_in(&r.active_config_path), color)
    ));
    let kb_parts: Vec<String> = r
        .kbs
        .iter()
        .map(|k| {
            let mut tags = Vec::new();
            if k.read_only {
                tags.push("ro");
            }
            if !k.exists {
                tags.push("missing");
            }
            let suffix = if tags.is_empty() {
                String::new()
            } else {
                format!(", {}", tags.join(", "))
            };
            format!("{} ({}{suffix})", s_in(&k.kb), k.entries)
        })
        .collect();
    let kbs_summary = if kb_parts.is_empty() {
        "(none)".to_owned()
    } else {
        kb_parts.join(", ")
    };
    lines.push(format!(
        "KBs:     {} total — {kbs_summary}",
        r.total_entries
    ));
    if !r.unreadable_kbs.is_empty() {
        let names: Vec<String> = r.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
        lines.push(format!(
            "Skipped: {} unreadable ({})",
            r.unreadable_kbs.len(),
            style_yellow(&names.join(", "), color)
        ));
    }

    render_status_leases_line(r, color, &mut lines);
    render_status_epistemic_and_lint(r, color, &mut lines);

    if !r.hints.is_empty() {
        let joined: Vec<String> = r
            .hints
            .iter()
            .map(|h| style_cyan(&s_in(h), color))
            .collect();
        lines.push(format!("Next:    {}", joined.join("  |  ")));
    }
    lines.join("\n")
}

fn render_status_leases_line(r: &StatusReport, color: bool, lines: &mut Vec<String>) {
    let remote_warn = if r.has_git_remote && !r.active_leases.is_empty() {
        format!(
            " {}",
            style_yellow("[local cache only — not synced via Git remote]", color)
        )
    } else if r.has_git_remote {
        format!(
            " {}",
            style_dim("(local cache only; Git remote detected)", color)
        )
    } else {
        String::new()
    };
    let ready_note = if r.ready_count > 0 {
        format!(", {} ready", r.ready_count)
    } else {
        String::new()
    };
    if r.active_leases.is_empty() {
        lines.push(format!("Leases:  0 active{ready_note}{remote_warn}"));
        return;
    }
    let shown: Vec<String> = r
        .active_leases
        .iter()
        .take(3)
        .map(|l| {
            format!(
                "{}:{} ({}, {})",
                s_in(&l.kb),
                s_in(&l.id),
                s_in(&l.worker_id),
                format_lease_expiry(l.expires_at)
            )
        })
        .collect();
    let more = if r.active_leases.len() > 3 {
        format!(" +{} more", r.active_leases.len() - 3)
    } else {
        String::new()
    };
    lines.push(format!(
        "Leases:  {} active{ready_note}{remote_warn} — {}{more}",
        r.active_leases.len(),
        shown.join("; ")
    ));
}

fn render_status_epistemic_and_lint(r: &StatusReport, color: bool, lines: &mut Vec<String>) {
    let stale_label = if r.stale_count > 0 {
        style_yellow(&format!("{} stale", r.stale_count), color)
    } else {
        style_green("0 stale", color)
    };
    let extras: Vec<String> = r
        .epistemic_counts
        .iter()
        .filter(|(k, v)| k.as_str() != "stale" && **v > 0)
        .map(|(k, v)| format!("{v} {}", s_in(k)))
        .collect();
    if extras.is_empty() {
        lines.push(format!("Stale:   {stale_label}"));
    } else {
        lines.push(format!("Stale:   {stale_label} ({})", extras.join(", ")));
    }

    let err_word = if r.lint.error_count == 1 {
        "error"
    } else {
        "errors"
    };
    let warn_word = if r.lint.warning_count == 1 {
        "warning"
    } else {
        "warnings"
    };
    let err_part = if r.lint.error_count > 0 {
        style_red(&format!("{} {err_word}", r.lint.error_count), color)
    } else {
        style_green("0 errors", color)
    };
    let warn_part = if r.lint.warning_count > 0 {
        style_yellow(&format!("{} {warn_word}", r.lint.warning_count), color)
    } else {
        "0 warnings".to_owned()
    };
    lines.push(format!(
        "Lint:    {err_part}, {warn_part} ({} checked)",
        r.lint.checked_entries
    ));
}

fn render_status_markdown(r: &StatusReport) -> String {
    let mut lines = vec![
        format!("## FeS2 Status (`{}`)", esc_cell(&r.library)),
        String::new(),
        format!(
            "- **Source:** `{}` ({})",
            s_in(&r.source_kind),
            s_in(&r.precedence_reason)
        ),
        format!("- **Config:** `{}`", s_in(&r.active_config_path)),
        format!(
            "- **Entries:** {} across {} KB(s)",
            r.total_entries,
            r.kbs.len()
        ),
        format!(
            "- **Leases:** {} active (ready: {})",
            r.active_leases.len(),
            r.ready_count
        ),
        format!("- **Stale verifications:** {}", r.stale_count),
        format!(
            "- **Lint:** {} errors, {} warnings ({} checked)",
            r.lint.error_count, r.lint.warning_count, r.lint.checked_entries
        ),
    ];
    if let Some(warn) = &r.ephemeral_lease_warning {
        lines.push(format!("- **Note:** {}", s_in(warn)));
    }
    if !r.kbs.is_empty() {
        lines.push(String::new());
        lines.push("| KB | Entries | Stale | Errors | Warnings |".to_owned());
        lines.push("| --- | ---: | ---: | ---: | ---: |".to_owned());
        for k in &r.kbs {
            lines.push(format!(
                "| `{}` | {} | {} | {} | {} |",
                esc_cell(&k.kb),
                k.entries,
                k.stale_entries,
                k.lint_errors,
                k.lint_warnings
            ));
        }
    }
    if !r.hints.is_empty() {
        lines.push(String::new());
        let cmds: Vec<String> = r.hints.iter().map(|h| format!("`{}`", s_in(h))).collect();
        lines.push(format!("**Next:** {}", cmds.join(" | ")));
    }
    lines.join("\n")
}
