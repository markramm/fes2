//! `fes status` — scannable 10-line workspace overview (active library, KB counts, leases,
//! stale verifications, lint summary, and next-command hints).

use crate::cli_args::OutputFormat;
use crate::render::render_error;
use crate::render_markdown::esc_cell;
use crate::render_sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render_style::{
    format_lease_expiry, style_bold, style_cyan, style_dim, style_green, style_red, style_yellow,
};
use clap::Args;
use fes2_engine::{library_which, Engine};
use fes2_model::{
    BrokenLinkBreakdown, ErrorCode, FesError, LeaseRecord, LibraryWhichOutcome, LintRequest,
    OrientRequest, Outcome, Principal, QueueBoardRequest, Request, UnreadableKb,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// CLI arguments for `fes status`.
#[derive(Debug, Args)]
pub struct StatusArgs {
    /// Optional knowledge base name filter
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
}

/// Structured output emitted by `fes status` (`--json`, `--format yaml`, etc.).
#[derive(Debug, Clone, Serialize)]
pub struct StatusReport {
    pub library: String,
    pub source_kind: String,
    pub active_config_path: String,
    pub precedence_reason: String,
    pub shadowed_count: usize,
    pub total_entries: usize,
    pub kbs: Vec<StatusKbRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
    pub active_leases: Vec<LeaseRecord>,
    pub has_git_remote: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ephemeral_lease_warning: Option<String>,
    pub epistemic_counts: BTreeMap<String, usize>,
    pub stale_count: usize,
    pub ready_count: usize,
    pub lint: StatusLintSummary,
    pub hints: Vec<String>,
}

/// Per-KB summary row inside [`StatusReport`].
#[derive(Debug, Clone, Serialize)]
pub struct StatusKbRow {
    pub kb: String,
    pub path: String,
    pub entries: usize,
    pub read_only: bool,
    pub exists: bool,
    pub has_git_remote: bool,
    pub stale_entries: usize,
    pub lint_errors: usize,
    pub lint_warnings: usize,
}

/// Lint rollup embedded inside [`StatusReport`].
#[derive(Debug, Clone, Serialize)]
pub struct StatusLintSummary {
    pub checked_entries: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub broken_links: BrokenLinkBreakdown,
}

pub(crate) struct StatusCliCtx<'a> {
    pub cwd: &'a Path,
    pub explicit_cwd: bool,
    pub kb_filter: Option<&'a str>,
    pub format: OutputFormat,
    pub color: bool,
    pub bin_name: &'a str,
}

pub(crate) fn run_status_command(ctx: &StatusCliCtx<'_>) -> i32 {
    match collect_status_report(ctx.cwd, ctx.explicit_cwd, ctx.kb_filter, ctx.bin_name) {
        Ok(report) => {
            let rendered = render_status_report(&report, ctx.format, ctx.color);
            if !rendered.is_empty()
                || !matches!(ctx.format, OutputFormat::Ids | OutputFormat::Jsonl)
            {
                let _ = crate::write_stdout_line(&rendered);
            }
            0
        }
        Err(err) => {
            eprintln!("{}", render_error(&err, ctx.format));
            err.code.exit_category().exit_code()
        }
    }
}

pub fn collect_status_report(
    cwd: &Path,
    explicit_cwd: bool,
    kb_filter: Option<&str>,
    bin_name: &str,
) -> Result<StatusReport, FesError> {
    collect_status_report_with_cache(cwd, explicit_cwd, None, kb_filter, bin_name)
}

pub fn collect_status_report_with_cache(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    kb_filter: Option<&str>,
    bin_name: &str,
) -> Result<StatusReport, FesError> {
    let which = library_which(cwd, explicit_cwd)?;
    let principal = Principal::local(crate::cli_convert::resolve_actor(None));
    let mut engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    if let Some(dir) = cache_dir_override {
        engine = engine.with_cache_dir(dir);
    }
    let mut session = engine.open_session()?;

    let kb_opt = kb_filter.map(str::to_owned);
    let orient_res = session.execute_as(
        &principal,
        Request::Orient(OrientRequest {
            kb: kb_opt.clone(),
            ..OrientRequest::default()
        }),
    )?;
    let Outcome::Orient(orient) = orient_res else {
        return Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from orient during status",
        ));
    };
    let board_res = session.execute_as(
        &principal,
        Request::QueueBoard(QueueBoardRequest {
            kb: kb_opt.clone(),
            summary: true,
            ..QueueBoardRequest::default()
        }),
    )?;
    let Outcome::QueueBoard(board) = board_res else {
        return Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from queue board during status",
        ));
    };
    let lint_res = session.execute_as(
        &principal,
        Request::Lint(LintRequest {
            kb: kb_opt,
            summary: true,
            ..LintRequest::default()
        }),
    )?;
    let Outcome::Lint(lint) = lint_res else {
        return Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from lint during status",
        ));
    };

    Ok(assemble_status_report(
        which, *orient, board, lint, kb_filter, bin_name,
    ))
}

fn assemble_status_report(
    which: LibraryWhichOutcome,
    orient: fes2_model::OrientOutcome,
    board: fes2_model::QueueBoardOutcome,
    lint: fes2_model::LintOutcome,
    kb_filter: Option<&str>,
    bin_name: &str,
) -> StatusReport {
    let orient_by_kb: BTreeMap<String, &fes2_model::KbOrientSummary> =
        orient.kbs.iter().map(|k| (k.kb.clone(), k)).collect();

    let mut kbs = Vec::new();
    let mut total_entries = 0usize;
    let mut has_git_remote = false;
    for k in &which.kbs {
        if let Some(filter) = kb_filter {
            if k.kb != filter {
                continue;
            }
        }
        let entries = orient_by_kb.get(&k.kb).map_or(0, |o| o.total_entries);
        let stale_entries = orient_by_kb
            .get(&k.kb)
            .and_then(|o| o.epistemic_counts.get("stale").copied())
            .unwrap_or(0);
        let (lint_errors, lint_warnings) = lint
            .per_kb
            .get(&k.kb)
            .map_or((0, 0), |s| (s.error_count, s.warning_count));
        let remote = k.exists && dir_has_git_remote(Path::new(&k.path));
        if remote {
            has_git_remote = true;
        }
        total_entries += entries;
        kbs.push(StatusKbRow {
            kb: k.kb.clone(),
            path: k.path.clone(),
            entries,
            read_only: k.read_only,
            exists: k.exists,
            has_git_remote: remote,
            stale_entries,
            lint_errors,
            lint_warnings,
        });
    }

    let stale_count = orient.epistemic_counts.get("stale").copied().unwrap_or(0);
    let ephemeral_lease_warning = has_git_remote.then(|| {
        "leases live in ephemeral local SQLite cache and are not shared over Git remotes".to_owned()
    });
    let hints = build_status_hints(
        bin_name,
        lint.error_count,
        lint.warning_count,
        stale_count,
        board.ready_count,
        which.shadowed_configs.len(),
    );

    StatusReport {
        library: which.library_name,
        source_kind: which.source_kind,
        active_config_path: which.active_config_path,
        precedence_reason: which.precedence_reason,
        shadowed_count: which.shadowed_configs.len(),
        total_entries,
        kbs,
        unreadable_kbs: orient.unreadable_kbs,
        active_leases: board.active_leases,
        has_git_remote,
        ephemeral_lease_warning,
        epistemic_counts: orient.epistemic_counts,
        stale_count,
        ready_count: board.ready_count,
        lint: StatusLintSummary {
            checked_entries: lint.checked_entries,
            error_count: lint.error_count,
            warning_count: lint.warning_count,
            broken_links: lint.broken_links,
        },
        hints,
    }
}

fn build_status_hints(
    bin: &str,
    lint_errors: usize,
    lint_warnings: usize,
    stale_count: usize,
    ready_count: usize,
    shadowed_count: usize,
) -> Vec<String> {
    let mut hints = Vec::new();
    if lint_errors > 0 {
        hints.push(format!("{bin} lint --severity error"));
    } else if lint_warnings > 0 {
        hints.push(format!("{bin} lint"));
    }
    if stale_count > 0 {
        hints.push(format!("{bin} query --epistemic stale"));
    }
    if ready_count > 0 {
        hints.push(format!("{bin} queue ready"));
    }
    if shadowed_count > 0 {
        hints.push(format!("{bin} library diff"));
    }
    hints
}

/// Fast `<0.1ms` pure-filesystem check for whether `start_dir` sits inside a Git repository
/// that configures at least one `[remote "..."]` section (supports standard `.git/` and worktrees).
pub(crate) fn dir_has_git_remote(start_dir: &Path) -> bool {
    let Some(git_dir) = find_git_dir(start_dir) else {
        return false;
    };
    let config_path = resolve_git_config_path(&git_dir);
    let Ok(raw) = std::fs::read_to_string(config_path) else {
        return false;
    };
    raw.lines()
        .map(str::trim)
        .any(|line| line.starts_with("[remote \"") && line.ends_with("\"]"))
}

fn find_git_dir(start_dir: &Path) -> Option<PathBuf> {
    let mut cur = start_dir;
    loop {
        let dot_git = cur.join(".git");
        if dot_git.is_dir() {
            return Some(dot_git);
        }
        if dot_git.is_file() {
            if let Ok(content) = std::fs::read_to_string(&dot_git) {
                if let Some(raw_target) = content
                    .lines()
                    .find_map(|l| l.trim().strip_prefix("gitdir:"))
                {
                    let target = PathBuf::from(raw_target.trim());
                    return Some(if target.is_absolute() {
                        target
                    } else {
                        cur.join(target)
                    });
                }
            }
            return None;
        }
        cur = cur.parent()?;
    }
}

fn resolve_git_config_path(git_dir: &Path) -> PathBuf {
    let commondir_file = git_dir.join("commondir");
    if let Ok(raw) = std::fs::read_to_string(&commondir_file) {
        let rel = raw.trim();
        if !rel.is_empty() {
            let common = Path::new(rel);
            let resolved = if common.is_absolute() {
                common.to_path_buf()
            } else {
                git_dir.join(common)
            };
            let common_cfg = resolved.join("config");
            if common_cfg.is_file() {
                return common_cfg;
            }
        }
    }
    git_dir.join("config")
}

pub(crate) fn render_status_report(r: &StatusReport, format: OutputFormat, color: bool) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Jsonl => serde_json::to_string(r).unwrap_or_else(|_| "{}".to_owned()),
        OutputFormat::Yaml => serde_yaml::to_string(r)
            .map(|s| s.trim_end_matches('\n').to_owned())
            .unwrap_or_else(|_| "---".to_owned()),
        OutputFormat::Ids => r
            .kbs
            .iter()
            .map(|k| s_in(&k.kb))
            .collect::<Vec<_>>()
            .join("\n"),
        OutputFormat::Markdown => s_ml(&render_status_markdown(r)),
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
    if r.active_leases.is_empty() {
        let ready_note = if r.ready_count > 0 {
            format!(", {} ready", r.ready_count)
        } else {
            String::new()
        };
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
        "Leases:  {} active{remote_warn} — {}{more}",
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

    let err_part = if r.lint.error_count > 0 {
        style_red(&format!("{} errors", r.lint.error_count), color)
    } else {
        style_green("0 errors", color)
    };
    let warn_part = if r.lint.warning_count > 0 {
        style_yellow(&format!("{} warnings", r.lint.warning_count), color)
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
