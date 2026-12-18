//! `fes status` — scannable 10-line workspace overview (active library, KB counts, leases,
//! stale verifications, lint summary, and next-command hints).

use crate::cli_args::OutputFormat;
use crate::cli_status_render::render_status_report;
use crate::daemon_client::try_execute_via_daemon;
use crate::render::render_error;
use clap::Args;
use fes2_engine::{library_which, Engine};
use fes2_model::{
    BrokenLinkBreakdown, ErrorCode, FesError, LeaseRecord, LibraryWhichOutcome, LintRequest,
    OrientRequest, Outcome, Principal, QueueBoardRequest, Request, UnreadableKb,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

const MAX_GIT_CONFIG_BYTES: u64 = 256 * 1024;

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
    let principal = Principal::local(crate::cli_convert::resolve_actor(None));
    let kb_opt = kb_filter.map(str::to_owned);
    let orient_req = Request::Orient(OrientRequest {
        kb: kb_opt.clone(),
        ..OrientRequest::default()
    });
    let board_req = Request::QueueBoard(QueueBoardRequest {
        kb: kb_opt.clone(),
        summary: true,
        ..QueueBoardRequest::default()
    });
    let lint_req = Request::Lint(LintRequest {
        kb: kb_opt,
        summary: true,
        ..LintRequest::default()
    });

    let (orient, board, lint) = if cache_dir_override.is_none() {
        if let Some(daemon_orient) = try_execute_via_daemon(cwd, &principal, &orient_req) {
            let orient = expect_orient(daemon_orient?)?;
            let board_res =
                try_execute_via_daemon(cwd, &principal, &board_req).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::IoError,
                        "daemon routing unavailable for queue board during status",
                    )
                })??;
            let lint_res =
                try_execute_via_daemon(cwd, &principal, &lint_req).ok_or_else(|| {
                    FesError::new(
                        ErrorCode::IoError,
                        "daemon routing unavailable for lint during status",
                    )
                })??;
            (orient, expect_board(board_res)?, expect_lint(lint_res)?)
        } else {
            execute_status_local(
                cwd,
                explicit_cwd,
                cache_dir_override,
                &principal,
                (orient_req, board_req, lint_req),
            )?
        }
    } else {
        execute_status_local(
            cwd,
            explicit_cwd,
            cache_dir_override,
            &principal,
            (orient_req, board_req, lint_req),
        )?
    };

    let which = library_which(cwd, explicit_cwd)?;
    Ok(assemble_status_report(
        which, orient, board, lint, kb_filter, bin_name,
    ))
}

fn execute_status_local(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    principal: &Principal,
    reqs: (Request, Request, Request),
) -> Result<
    (
        fes2_model::OrientOutcome,
        fes2_model::QueueBoardOutcome,
        fes2_model::LintOutcome,
    ),
    FesError,
> {
    let mut engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    if let Some(dir) = cache_dir_override {
        engine = engine.with_cache_dir(dir);
    }
    let mut session = engine.open_session()?;
    let orient = expect_orient(session.execute_as(principal, reqs.0)?)?;
    let board = expect_board(session.execute_as(principal, reqs.1)?)?;
    let lint = expect_lint(session.execute_as(principal, reqs.2)?)?;
    Ok((orient, board, lint))
}

fn expect_orient(outcome: Outcome) -> Result<fes2_model::OrientOutcome, FesError> {
    if let Outcome::Orient(o) = outcome {
        Ok(*o)
    } else {
        Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from orient during status",
        ))
    }
}

fn expect_board(outcome: Outcome) -> Result<fes2_model::QueueBoardOutcome, FesError> {
    if let Outcome::QueueBoard(b) = outcome {
        Ok(b)
    } else {
        Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from queue board during status",
        ))
    }
}

fn expect_lint(outcome: Outcome) -> Result<fes2_model::LintOutcome, FesError> {
    if let Outcome::Lint(l) = outcome {
        Ok(l)
    } else {
        Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome from lint during status",
        ))
    }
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
    let mut visible_kbs: BTreeSet<&str> = orient.kbs.iter().map(|k| k.kb.as_str()).collect();
    for u in &orient.unreadable_kbs {
        visible_kbs.insert(u.kb.as_str());
    }

    let mut kbs = Vec::new();
    let mut total_entries = 0usize;
    let mut has_git_remote = false;
    for k in &which.kbs {
        if let Some(filter) = kb_filter {
            if k.kb != filter {
                continue;
            }
        }
        if !visible_kbs.contains(k.kb.as_str()) {
            continue;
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
        library: orient.library,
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
    let start = std::fs::canonicalize(start_dir).unwrap_or_else(|_| start_dir.to_path_buf());
    let Some(git_dir) = find_git_dir(&start) else {
        return false;
    };
    let config_path = resolve_git_config_path(&git_dir);
    let Ok(file) = std::fs::File::open(config_path) else {
        return false;
    };
    let mut raw = String::new();
    if file
        .take(MAX_GIT_CONFIG_BYTES)
        .read_to_string(&mut raw)
        .is_err()
    {
        return false;
    }
    raw.lines()
        .map(str::trim)
        .any(|line| line.starts_with("[remote \"") && line.contains("\"]"))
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
