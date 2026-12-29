//! `fes pulse`: one triage report across every KB in the active library.
//!
//! It lists what needs attention first (open asks, retests due, leases that are stale or about to
//! expire, lint errors, stale verifications), then what is ready to pull and what awaits review.

use crate::cli::args::OutputFormat;
use crate::cli::pulse_render::render_pulse_report;
use crate::daemon::client::try_execute_via_daemon;
use crate::render::render_error;
use chrono::{DateTime, Duration, Utc};
use clap::Args;
use fes2_engine::Engine;
use fes2_model::{
    EntryKey, FesError, GetRequest, LeaseRecord, LintOutcome, LintRequest, OrientOutcome,
    OrientRequest, Outcome, Principal, QueueAskItem, QueueAsksOutcome, QueueAsksRequest,
    QueueBoardOutcome, QueueBoardRequest, QueueItem, QueueReadyOutcome, QueueReadyRequest,
    QueueRetestDueOutcome, QueueRetestDueRequest, QueueReviewQueueOutcome, QueueReviewQueueRequest,
    Request, UnreadableKb,
};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Ten years: past any useful threshold, and safe to turn into a duration.
const MAX_THRESHOLD_MINS: u64 = 5_256_000;

/// CLI arguments for `fes pulse`.
#[derive(Debug, Args)]
pub struct PulseArgs {
    /// Optional knowledge base name filter
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Maximum items per triage bucket (0 = unlimited)
    #[arg(long, default_value_t = 10)]
    pub limit: usize,
    /// Emit a compact single-line terminal status summary
    #[arg(long)]
    pub oneline: bool,
    /// Flag leases whose holder has written nothing (entry edit or `.kb/meta/` record) for N minutes as Tier 1
    #[arg(long = "stale-mins", value_parser = clap::value_parser!(u64).range(..=MAX_THRESHOLD_MINS))]
    pub stale_mins: Option<u64>,
    /// Flag leases whose TTL expires within N minutes as Tier 1
    #[arg(long = "expiring-mins", value_parser = clap::value_parser!(u64).range(..=MAX_THRESHOLD_MINS))]
    pub expiring_mins: Option<u64>,
}

/// Active lease promoted to Tier 1 by `--stale-mins` and/or `--expiring-mins`.
#[derive(Debug, Clone, Serialize)]
pub struct FlaggedLease {
    pub kb: String,
    pub id: String,
    pub worker_id: String,
    pub expires_at: DateTime<Utc>,
    pub reasons: Vec<String>,
}

/// Structured multi-KB triage report emitted by `fes pulse`.
#[derive(Debug, Clone, Serialize)]
pub struct PulseReport {
    pub library: String,
    pub kb_count: usize,
    pub total_entries: usize,
    pub stale_count: usize,
    pub lint_errors: usize,
    pub lint_warnings: usize,
    pub asks_total: usize,
    pub asks: Vec<QueueAskItem>,
    pub retest_due_total: usize,
    pub active_leases: Vec<LeaseRecord>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flagged_leases: Vec<FlaggedLease>,
    pub ready_total: usize,
    pub ready: Vec<QueueItem>,
    pub review_total: usize,
    pub review: Vec<QueueItem>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
}

pub(crate) struct PulseCliCtx<'a> {
    pub cwd: &'a Path,
    pub explicit_cwd: bool,
    pub kb_filter: Option<&'a str>,
    pub limit: usize,
    pub oneline: bool,
    pub stale_mins: Option<u64>,
    pub expiring_mins: Option<u64>,
    pub format: OutputFormat,
    pub color: bool,
}

pub(crate) fn run_pulse_command(ctx: &PulseCliCtx<'_>) -> i32 {
    match collect_pulse_report_with_thresholds(
        ctx.cwd,
        ctx.explicit_cwd,
        None,
        ctx.kb_filter,
        ctx.limit,
        LeaseThresholds {
            stale_mins: ctx.stale_mins,
            expiring_mins: ctx.expiring_mins,
        },
    ) {
        Ok(report) => {
            let rendered = render_pulse_report(&report, ctx.format, ctx.oneline, ctx.color);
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

/// Minutes after which a lease is flagged as stale, or as about to expire. `None` turns a check off.
#[derive(Debug, Clone, Copy, Default)]
pub struct LeaseThresholds {
    pub stale_mins: Option<u64>,
    pub expiring_mins: Option<u64>,
}

pub fn collect_pulse_report(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    kb_filter: Option<&str>,
    limit: usize,
) -> Result<PulseReport, FesError> {
    collect_pulse_report_with_thresholds(
        cwd,
        explicit_cwd,
        cache_dir_override,
        kb_filter,
        limit,
        LeaseThresholds::default(),
    )
}

pub fn collect_pulse_report_with_thresholds(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    kb_filter: Option<&str>,
    limit: usize,
    LeaseThresholds {
        stale_mins,
        expiring_mins,
    }: LeaseThresholds,
) -> Result<PulseReport, FesError> {
    let principal = Principal::local(crate::cli::convert::resolve_actor(None));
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
    let asks_req = Request::QueueAsks(QueueAsksRequest {
        kb: kb_opt.clone(),
        for_actor: None,
        kind: None,
        limit,
    });
    let retest_req = Request::QueueRetestDue(QueueRetestDueRequest {
        kb: kb_opt.clone(),
        undated: false,
        limit,
    });
    let ready_req = Request::QueueReady(QueueReadyRequest {
        kb: kb_opt.clone(),
        limit,
        leaf_only: true,
        ..QueueReadyRequest::default()
    });
    let review_req = Request::QueueReviewQueue(QueueReviewQueueRequest {
        kb: kb_opt.clone(),
        limit,
    });
    let lint_req = Request::Lint(LintRequest {
        kb: kb_opt,
        summary: true,
        ..LintRequest::default()
    });

    let parts = if cache_dir_override.is_none() {
        if let Some(first) = try_execute_via_daemon(cwd, explicit_cwd, &principal, &orient_req) {
            PulseParts {
                orient: expect_orient(first?)?,
                board: expect_board(exec_daemon(cwd, explicit_cwd, &principal, &board_req)?)?,
                asks: expect_asks(exec_daemon(cwd, explicit_cwd, &principal, &asks_req)?)?,
                retest: expect_retest(exec_daemon(cwd, explicit_cwd, &principal, &retest_req)?)?,
                ready: expect_ready(exec_daemon(cwd, explicit_cwd, &principal, &ready_req)?)?,
                review: expect_review(exec_daemon(cwd, explicit_cwd, &principal, &review_req)?)?,
                lint: expect_lint(exec_daemon(cwd, explicit_cwd, &principal, &lint_req)?)?,
            }
        } else {
            collect_local(
                cwd,
                explicit_cwd,
                cache_dir_override,
                &principal,
                PulseReqs {
                    orient: orient_req,
                    board: board_req,
                    asks: asks_req,
                    retest: retest_req,
                    ready: ready_req,
                    review: review_req,
                    lint: lint_req,
                },
            )?
        }
    } else {
        collect_local(
            cwd,
            explicit_cwd,
            cache_dir_override,
            &principal,
            PulseReqs {
                orient: orient_req,
                board: board_req,
                asks: asks_req,
                retest: retest_req,
                ready: ready_req,
                review: review_req,
                lint: lint_req,
            },
        )?
    };

    let mut report = assemble_pulse_report(parts);
    if (stale_mins.is_some() || expiring_mins.is_some()) && !report.active_leases.is_empty() {
        report.flagged_leases = evaluate_flagged_leases(
            cwd,
            explicit_cwd,
            cache_dir_override,
            &principal,
            &report.active_leases,
            stale_mins,
            expiring_mins,
            Utc::now(),
        );
    }
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn evaluate_flagged_leases(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    principal: &Principal,
    leases: &[LeaseRecord],
    stale_mins: Option<u64>,
    expiring_mins: Option<u64>,
    now: DateTime<Utc>,
) -> Vec<FlaggedLease> {
    let kb_paths: HashMap<String, PathBuf> = if stale_mins.is_some() {
        fes2_engine::library_which(cwd, explicit_cwd)
            .map(|w| {
                w.kbs
                    .into_iter()
                    .map(|k| (k.kb, PathBuf::from(k.path)))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        HashMap::new()
    };

    let last_activity_map = if stale_mins.is_some() {
        collect_lease_last_activity(
            cwd,
            explicit_cwd,
            cache_dir_override,
            principal,
            leases,
            &kb_paths,
        )
    } else {
        HashMap::new()
    };

    let mut flagged = Vec::new();
    for lease in leases {
        let mut reasons = Vec::new();
        if let Some(stale_thresh) = stale_mins {
            let last_active = last_activity_map
                .get(&lease.key())
                .copied()
                .unwrap_or(lease.claimed_at);
            let idle = now.signed_duration_since(last_active);
            let thresh_dur = Duration::minutes(stale_thresh as i64);
            if idle >= thresh_dur {
                let idle_mins = idle.num_minutes().max(0);
                reasons.push(format!(
                    "stale: no activity for {idle_mins}m (threshold {stale_thresh}m)"
                ));
            }
        }
        if let Some(exp_thresh) = expiring_mins {
            let remaining = lease.expires_at.signed_duration_since(now);
            let thresh_dur = Duration::minutes(exp_thresh as i64);
            if remaining <= thresh_dur {
                if remaining.num_seconds() < 0 {
                    let ago_mins = (-remaining.num_minutes()).max(0);
                    reasons.push(format!(
                        "expiring: expired {ago_mins}m ago (threshold {exp_thresh}m)"
                    ));
                } else {
                    let left_mins = remaining.num_minutes().max(0);
                    reasons.push(format!(
                        "expiring: expires in {left_mins}m (threshold {exp_thresh}m)"
                    ));
                }
            }
        }
        if !reasons.is_empty() {
            flagged.push(FlaggedLease {
                kb: lease.kb.clone(),
                id: lease.id.clone(),
                worker_id: lease.worker_id.clone(),
                expires_at: lease.expires_at,
                reasons,
            });
        }
    }
    flagged
}

fn collect_lease_last_activity(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    principal: &Principal,
    leases: &[LeaseRecord],
    kb_paths: &HashMap<String, PathBuf>,
) -> HashMap<EntryKey, DateTime<Utc>> {
    let mut engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    if let Some(dir) = cache_dir_override {
        engine = engine.with_cache_dir(dir);
    }
    let Ok(session) = engine.open_session() else {
        return HashMap::new();
    };
    let Ok(read) = session.open_read_session() else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    for lease in leases {
        let entry = read.execute_as(
            principal,
            Request::Get(GetRequest {
                kb: Some(lease.kb.clone()),
                id: lease.id.clone(),
                ..GetRequest::default()
            }),
        );
        let activity = match (kb_paths.get(&lease.kb), entry) {
            (Some(root), Ok(Outcome::Entry(entry))) => {
                fes2_engine::lease_last_activity(root, &entry.path, &lease.id, &lease.worker_id)
            }
            _ => None,
        };
        let latest = activity.map_or(lease.claimed_at, |at| at.max(lease.claimed_at));
        out.insert(lease.key(), latest);
    }
    out
}

struct PulseReqs {
    orient: Request,
    board: Request,
    asks: Request,
    retest: Request,
    ready: Request,
    review: Request,
    lint: Request,
}

struct PulseParts {
    orient: OrientOutcome,
    board: QueueBoardOutcome,
    asks: QueueAsksOutcome,
    retest: QueueRetestDueOutcome,
    ready: QueueReadyOutcome,
    review: QueueReviewQueueOutcome,
    lint: LintOutcome,
}

fn exec_daemon(
    cwd: &Path,
    explicit_cwd: bool,
    principal: &Principal,
    req: &Request,
) -> Result<Outcome, FesError> {
    try_execute_via_daemon(cwd, explicit_cwd, principal, req).ok_or_else(|| {
        FesError::new(
            fes2_model::ErrorCode::IoError,
            "daemon routing unavailable during pulse",
        )
    })?
}

fn collect_local(
    cwd: &Path,
    explicit_cwd: bool,
    cache_dir_override: Option<&Path>,
    principal: &Principal,
    reqs: PulseReqs,
) -> Result<PulseParts, FesError> {
    let mut engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    if let Some(dir) = cache_dir_override {
        engine = engine.with_cache_dir(dir);
    }
    let session = engine.open_session()?;
    let read = session.open_read_session()?;
    Ok(PulseParts {
        orient: expect_orient(read.execute_as(principal, reqs.orient)?)?,
        board: expect_board(read.execute_as(principal, reqs.board)?)?,
        asks: expect_asks(read.execute_as(principal, reqs.asks)?)?,
        retest: expect_retest(read.execute_as(principal, reqs.retest)?)?,
        ready: expect_ready(read.execute_as(principal, reqs.ready)?)?,
        review: expect_review(read.execute_as(principal, reqs.review)?)?,
        lint: expect_lint(read.execute_as(principal, reqs.lint)?)?,
    })
}

fn assemble_pulse_report(parts: PulseParts) -> PulseReport {
    let total_entries = parts.orient.kbs.iter().map(|k| k.total_entries).sum();
    let stale_count = parts
        .orient
        .epistemic_counts
        .get("stale")
        .copied()
        .unwrap_or(0);
    PulseReport {
        library: parts.orient.library,
        kb_count: parts.orient.kbs.len(),
        total_entries,
        stale_count,
        lint_errors: parts.lint.error_count,
        lint_warnings: parts.lint.warning_count,
        asks_total: parts.asks.total,
        asks: parts.asks.items,
        retest_due_total: parts.retest.total,
        active_leases: parts.board.active_leases,
        flagged_leases: Vec::new(),
        ready_total: parts.ready.total_ready,
        ready: parts.ready.items,
        review_total: parts.review.total,
        review: parts.review.items,
        unreadable_kbs: parts.orient.unreadable_kbs,
    }
}

fn expect_orient(o: Outcome) -> Result<OrientOutcome, FesError> {
    if let Outcome::Orient(v) = o {
        Ok(*v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse orient",
        ))
    }
}

fn expect_board(o: Outcome) -> Result<QueueBoardOutcome, FesError> {
    if let Outcome::QueueBoard(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse board",
        ))
    }
}

fn expect_asks(o: Outcome) -> Result<QueueAsksOutcome, FesError> {
    if let Outcome::QueueAsks(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse asks",
        ))
    }
}

fn expect_retest(o: Outcome) -> Result<QueueRetestDueOutcome, FesError> {
    if let Outcome::QueueRetestDue(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse retest",
        ))
    }
}

fn expect_ready(o: Outcome) -> Result<QueueReadyOutcome, FesError> {
    if let Outcome::QueueReady(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse ready",
        ))
    }
}

fn expect_review(o: Outcome) -> Result<QueueReviewQueueOutcome, FesError> {
    if let Outcome::QueueReviewQueue(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse review",
        ))
    }
}

fn expect_lint(o: Outcome) -> Result<LintOutcome, FesError> {
    if let Outcome::Lint(v) = o {
        Ok(v)
    } else {
        Err(FesError::new(
            fes2_model::ErrorCode::IoError,
            "unexpected outcome for pulse lint",
        ))
    }
}
