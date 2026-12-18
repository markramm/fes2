//! Thin CLI (`fes2` and `fes` alias) transport surface over `fes2_engine::Engine`.
//!
//! Physically isolated from `rusqlite` and `fes2-patch` by Cargo workspace DAG rules (ADR-0006 §1).

pub mod cli_args;
pub mod cli_artifact_args;
mod cli_clap_error;
pub mod cli_completions;
pub mod cli_convert;
pub mod cli_help_guides;
mod cli_help_topics;
mod cli_library_drift;
pub mod cli_meta_args;
mod cli_meta_convert;
pub mod cli_query_args;
mod cli_query_batch;
mod cli_query_convert;
mod cli_queue_actions;
pub mod cli_queue_args;
mod cli_registry;
pub mod cli_serve_args;
mod cli_timeline_parse;
pub mod cli_version;
mod cli_write_convert;
pub mod daemon;
mod daemon_auth;
mod daemon_banner;
mod daemon_client;
mod daemon_events;
mod daemon_http;
mod daemon_http_assets;
mod daemon_http_assets_fs;
pub mod daemon_http_cors;
mod daemon_http_discovery;
mod daemon_http_inspector;
mod daemon_http_inspector_ui;
mod daemon_http_rpc;
mod daemon_http_sse;
mod daemon_http_wire;
mod daemon_limits;
mod daemon_replay;
#[cfg(unix)]
mod daemon_unix;
pub mod daemon_watch;
pub mod mcp;
mod mcp_args;
mod mcp_queue_tools;
mod mcp_read_builders;
mod mcp_schemas;
mod mcp_summary;
mod mcp_summary_detail;
pub mod mcp_tools;
mod mcp_write_schemas;
mod mcp_write_tools;
mod proviso_common;
pub mod render;
mod render_artifact;
mod render_claims;
mod render_json;
mod render_markdown;
mod render_markdown_ops;
mod render_markdown_queue;
mod render_meta;
mod render_orient;
mod render_outline;
pub mod render_queue;
pub mod render_sanitize;
pub mod render_schema;
mod render_schema_compact;
mod render_schema_protocols;
pub mod setup_skill;
mod setup_skill_templates;

use clap::Parser;
use cli_args::{Cli, Commands, MetaSubcommand, OutputFormat, SkillSubcommand};
use cli_convert::into_engine_request;
use fes2_engine::Engine;
use fes2_model::{ErrorCode, FesError, Outcome, Request};
use render::{render_error, render_outcome_with_view, RenderView};
use serde_json::json;
use std::io::{BufRead, ErrorKind, IsTerminal, Write};
use std::path::Path;

pub fn run_cli() -> i32 {
    run_cli_from(std::env::args_os())
}

pub fn run_cli_from<I, T>(args: I) -> i32
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let raw_args: Vec<std::ffi::OsString> = args.into_iter().map(Into::into).collect();
    if let Some(guide) = cli_help_guides::try_intercept_help_topic(&raw_args) {
        let _ = write_stdout_line(guide);
        return 0;
    }
    let normalized_args = cli_clap_error::normalize_query_has_meta_args(&raw_args);
    let mut cli = match Cli::try_parse_from(&normalized_args) {
        Ok(parsed) => parsed,
        Err(clap_err) => return cli_clap_error::handle_clap_parse_error(&raw_args, clap_err),
    };

    let stdout_is_tty = std::io::stdout().is_terminal();
    let explicit_format = match cli.explicit_format_flag() {
        Ok(f) => f,
        Err(err) => {
            let env_format = std::env::var("FES2_FORMAT").ok();
            let err_fmt = cli_clap_error::resolve_clap_error_format(
                &raw_args,
                stdout_is_tty,
                env_format.as_deref(),
            );
            emit_error(&err, err_fmt);
            return err.code.exit_category().exit_code();
        }
    };
    let format = match cli.resolve_format(stdout_is_tty) {
        Ok(f) => f,
        Err(err) => {
            let err_fmt = cli_clap_error::resolve_clap_error_format(&raw_args, stdout_is_tty, None);
            emit_error(&err, err_fmt);
            return err.code.exit_category().exit_code();
        }
    };
    let has_explicit_cwd = cli.cwd.is_some();
    let cwd = match cli.cwd {
        Some(dir) => dir,
        None => match std::env::current_dir() {
            Ok(d) => d,
            Err(err) => {
                let msg = render_sanitize::sanitize_terminal_inline(&err.to_string());
                eprintln!("error: failed resolving current directory: {msg}");
                return 3;
            }
        },
    };

    if let Some(code) = dispatch_transport_command(
        &cli.command,
        &cwd,
        has_explicit_cwd,
        format,
        explicit_format,
    ) {
        return code;
    }

    let mut view = render_view_for_command(&cli.command);
    if let Commands::Query(q) = cli.command {
        if q.batch {
            return cli_query_batch::run_query_batch(q, &cwd, has_explicit_cwd, format, view);
        }
        cli.command = Commands::Query(q);
    }
    let request = match into_engine_request(cli.command, &cwd) {
        Ok(req) => req,
        Err(err) => {
            emit_error(&err, format);
            return err.code.exit_category().exit_code();
        }
    };

    view.hide_entry_fields = should_hide_entry_fields(&request);

    let principal = fes2_model::Principal::local(cli_convert::resolve_actor(None));
    let exec_result = if let Some(daemon_res) =
        daemon_client::try_execute_via_daemon(&cwd, &principal, &request)
    {
        daemon_res
    } else {
        Engine::new(&cwd)
            .with_explicit_cwd(has_explicit_cwd)
            .execute_as(&principal, request)
    };
    match exec_result {
        Ok(outcome) => render_and_exit_outcome(outcome, format, view),
        Err(err) => {
            emit_error(&err, format);
            err.code.exit_category().exit_code()
        }
    }
}

fn render_view_for_command(cmd: &Commands) -> RenderView {
    let (meta_compact, meta_limit) =
        if let Commands::Meta(MetaSubcommand::List { compact, limit, .. }) = cmd {
            (*compact, *limit)
        } else {
            (false, None)
        };
    RenderView {
        hide_entry_fields: false,
        projected_fields: matches!(cmd, Commands::Get { fields, .. } if !fields.is_empty()),
        tags_only: matches!(cmd, Commands::Tags(_)),
        meta_latest_only: matches!(cmd, Commands::Meta(MetaSubcommand::Log { .. })),
        meta_compact,
        meta_limit,
        schema_compact: matches!(
            cmd,
            Commands::Schema {
                entry_type: None,
                verbose: false,
                ..
            }
        ),
        terminal: render_sanitize::RenderOptions::detect(),
    }
}

fn render_and_exit_outcome(outcome: Outcome, format: OutputFormat, view: RenderView) -> i32 {
    let unreadable = outcome.unreadable_kbs();
    if !unreadable.is_empty() && matches!(format, OutputFormat::Text | OutputFormat::Markdown) {
        let summary = format_unreadable_kbs_warning(unreadable);
        let _ = writeln!(std::io::stderr().lock(), "{summary}");
    }
    let rendered = render_outcome_with_view(&outcome, format, view);
    if (!rendered.is_empty() || !matches!(format, OutputFormat::Ids | OutputFormat::Jsonl))
        && !write_stdout_line(&rendered)
    {
        return 0;
    }
    if let Outcome::Lint(lint) = &outcome {
        if lint.error_count > 0 {
            return 5;
        }
    }
    if let Outcome::ArtifactVerify(verify) = &outcome {
        if verify.error_count > 0 {
            return 5;
        }
    }
    0
}

fn format_unreadable_kbs_warning(unreadable: &[fes2_model::UnreadableKb]) -> String {
    let names: Vec<String> = unreadable
        .iter()
        .map(|u| {
            format!(
                "{} ({})",
                render_sanitize::sanitize_terminal_inline(&u.kb),
                u.error_code.as_str()
            )
        })
        .collect();
    format!(
        "warning: skipped {} unreadable KB(s): {}",
        unreadable.len(),
        names.join(", ")
    )
}

fn should_hide_entry_fields(request: &Request) -> bool {
    render_json::entry_fields_hide_mask(request).is_some_and(|mask| mask.hides_first())
}

fn dispatch_transport_command(
    cmd: &Commands,
    cwd: &Path,
    explicit_cwd: bool,
    format: OutputFormat,
    explicit_format: Option<OutputFormat>,
) -> Option<i32> {
    match cmd {
        Commands::Batch => Some(run_batch_stdin(cwd, explicit_cwd)),
        Commands::Mcp => Some(mcp::run_mcp_stdio(cwd, &cli_convert::resolve_actor(None))),
        Commands::Version => Some(cli_version::run_version_command(format)),
        Commands::Guide { topic } => Some(cli_help_guides::run_guide_command(
            topic.as_deref(),
            explicit_format,
        )),
        Commands::Completions { shell } => Some(cli_completions::run_completions_command(*shell)),
        Commands::McpSetup {
            project,
            command,
            no_cwd,
            force,
        } => Some(setup_skill::run_mcp_setup(
            cwd,
            setup_skill::McpSetupOptions {
                project: *project,
                command,
                no_cwd: *no_cwd,
                force: *force,
            },
            format,
        )),
        Commands::Skill {
            action:
                SkillSubcommand::Install {
                    target,
                    dir,
                    project,
                    global,
                    force,
                },
        } => Some(setup_skill::run_skill_install(
            cwd,
            setup_skill::SkillInstallOptions {
                target: *target,
                dir: dir.as_deref(),
                project: *project,
                global: *global,
                force: *force,
            },
            format,
        )),
        Commands::Kb { action } => Some(cli_registry::run_kb_command(action, cwd, format)),
        Commands::Library { action } => Some(cli_registry::run_library_command(
            action,
            cwd,
            explicit_cwd,
            format,
        )),
        Commands::Serve(serve) => Some(run_cli_serve_command(serve, cwd, format)),
        Commands::Init { .. }
        | Commands::Orient { .. }
        | Commands::Schema { .. }
        | Commands::Query(_)
        | Commands::Tags(_)
        | Commands::Timeline(_)
        | Commands::Link(_)
        | Commands::Get { .. }
        | Commands::Section { .. }
        | Commands::Neighbors { .. }
        | Commands::Create(_)
        | Commands::Patch(_)
        | Commands::Move { .. }
        | Commands::Delete { .. }
        | Commands::Meta(_)
        | Commands::Claims(_)
        | Commands::Artifact(_)
        | Commands::Queue(_)
        | Commands::Commit { .. }
        | Commands::Lint { .. }
        | Commands::Migrate(_)
        | Commands::Sync { .. }
        | Commands::Health
        | Commands::Cache { .. }
        | Commands::Feedback { .. } => None,
    }
}

fn run_cli_serve_command(serve: &cli_args::ServeArgs, cwd: &Path, format: OutputFormat) -> i32 {
    daemon::run_serve_with_options(
        daemon::DaemonConfig {
            cwd: cwd.to_path_buf(),
            cache_dir: None,
            bind: serve.bind.clone(),
            socket: serve.socket.clone(),
            token_file: serve.token_file.clone(),
            sync_interval_ms: daemon_watch::DEFAULT_FALLBACK_SYNC_INTERVAL_MS,
            authorizer: None,
        },
        &daemon::ServeRunOptions {
            allow_origins: serve.allow_origin.clone(),
            format,
            open_browser: serve.open,
        },
    )
}

/// BrokenPipe-safe stdout writer so `fes query ... | head -n 1` exits 0 cleanly without panicking.
fn write_stdout_line(text: &str) -> bool {
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{text}") {
        Ok(()) => true,
        Err(e) if e.kind() == ErrorKind::BrokenPipe => false,
        Err(_) => false,
    }
}

fn run_batch_stdin(cwd: &Path, explicit_cwd: bool) -> i32 {
    let engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    let mut session: Option<fes2_engine::EngineSession> = None;
    let stdin = std::io::stdin();
    let mut exit_code = 0;

    for (idx, line_res) in stdin.lock().lines().enumerate() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) => {
                let err = FesError::new(ErrorCode::IoError, format!("batch stdin error: {e}"));
                let line_json =
                    serde_json::to_string(&json!({ "ok": false, "step": idx, "error": err }))
                        .unwrap_or_else(|_| "{\"ok\":false}".to_owned());
                let _ = write_stdout_line(&line_json);
                return 3;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let argv: Vec<String> = match serde_json::from_str(trimmed) {
            Ok(arr) => arr,
            Err(e) => {
                let err = FesError::new(
                    ErrorCode::InvalidArgument,
                    format!(
                        "batch line {}: expected JSON string array (e.g. [\"query\", \"term\"]): {e}",
                        idx + 1
                    ),
                );
                let line_json =
                    serde_json::to_string(&json!({ "ok": false, "step": idx, "error": err }))
                        .unwrap_or_else(|_| "{\"ok\":false}".to_owned());
                if !write_stdout_line(&line_json) {
                    return 2;
                }
                if exit_code == 0 {
                    exit_code = 2;
                }
                continue;
            }
        };
        let mut full_argv: Vec<std::ffi::OsString> = Vec::with_capacity(argv.len() + 1);
        full_argv.push(std::ffi::OsString::from("fes2"));
        full_argv.extend(argv.into_iter().map(std::ffi::OsString::from));

        match exec_batch_step(cwd, &engine, &mut session, full_argv) {
            Ok((hide_mask, outcome)) => {
                if exit_code == 0 {
                    if let Outcome::Lint(lint) = &outcome {
                        if lint.error_count > 0 {
                            exit_code = 5;
                        }
                    } else if let Outcome::ArtifactVerify(v) = &outcome {
                        if v.error_count > 0 {
                            exit_code = 5;
                        }
                    }
                }
                let result_val =
                    render_json::outcome_to_json_value_with_mask(&outcome, hide_mask.as_ref());
                let line_json = serde_json::to_string(
                    &json!({ "ok": true, "step": idx, "result": result_val }),
                )
                .unwrap_or_else(|_| "{\"ok\":true}".to_owned());
                if !write_stdout_line(&line_json) {
                    return 0;
                }
            }
            Err(err) => {
                if exit_code == 0 {
                    exit_code = err.code.exit_category().exit_code();
                }
                let line_json =
                    serde_json::to_string(&json!({ "ok": false, "step": idx, "error": err }))
                        .unwrap_or_else(|_| "{\"ok\":false}".to_owned());
                if !write_stdout_line(&line_json) {
                    return exit_code;
                }
            }
        }
    }
    exit_code
}

fn exec_batch_step(
    cwd: &Path,
    engine: &Engine,
    session: &mut Option<fes2_engine::EngineSession>,
    full_argv: Vec<std::ffi::OsString>,
) -> Result<(Option<render_json::EntryFieldsHideMask>, Outcome), FesError> {
    let principal = fes2_model::Principal::local(cli_convert::resolve_actor(None));
    let normalized = cli_clap_error::normalize_query_has_meta_args(&full_argv);
    let sub_cli = Cli::try_parse_from(&normalized)
        .map_err(|ce| cli_clap_error::clap_error_to_fes_error(&ce))?;
    let req = into_engine_request(sub_cli.command, cwd)?;
    let hide_mask = render_json::entry_fields_hide_mask(&req);
    if let Some(daemon_res) = daemon_client::try_execute_via_daemon(cwd, &principal, &req) {
        return daemon_res.map(|outcome| (hide_mask, outcome));
    }
    let outcome = match req {
        Request::Init(_) | Request::Feedback(_) | Request::Migrate(_) | Request::CacheGc(_) => {
            engine.execute_as(&principal, req)?
        }
        other @ (Request::Orient(_)
        | Request::Query(_)
        | Request::Get(_)
        | Request::GetMany(_)
        | Request::Section(_)
        | Request::Create(_)
        | Request::Patch(_)
        | Request::Move(_)
        | Request::Delete(_)
        | Request::MetaAppend(_)
        | Request::MetaResolve(_)
        | Request::MetaList(_)
        | Request::Claims(_)
        | Request::MetaStaleDiff(_)
        | Request::MetaIngestProviso(_)
        | Request::MetaInline(_)
        | Request::Neighbors(_)
        | Request::Schema(_)
        | Request::Lint(_)
        | Request::QueueBoard(_)
        | Request::QueueReady(_)
        | Request::QueueCheckReady(_)
        | Request::QueueReviewQueue(_)
        | Request::QueueOldest(_)
        | Request::QueueRetestDue(_)
        | Request::QueueAsks(_)
        | Request::QueuePullNext(_)
        | Request::QueueClaim(_)
        | Request::QueueHeartbeat(_)
        | Request::QueueRelease(_)
        | Request::QueueSubmit(_)
        | Request::QueueReview(_)
        | Request::QueuePark(_)
        | Request::QueueUnpark(_)
        | Request::QueueAbsorb(_)
        | Request::QueueTransition(_)
        | Request::QueuePulse(_)
        | Request::Commit(_)
        | Request::ArtifactAttach(_)
        | Request::ArtifactAttachLayer(_)
        | Request::ArtifactIngestProviso(_)
        | Request::ArtifactVerify(_)
        | Request::ArtifactSlice(_)
        | Request::Sync { .. }
        | Request::Health) => {
            let sess = match session {
                Some(existing) => existing,
                None => session.insert(engine.open_session()?),
            };
            sess.sync_for_request(&principal, &other)?;
            sess.execute_as(&principal, other)?
        }
    };
    Ok((hide_mask, outcome))
}

fn emit_error(err: &FesError, format: OutputFormat) {
    let rendered = render_error(err, format);
    match format {
        OutputFormat::Json
        | OutputFormat::Jsonl
        | OutputFormat::Yaml
        | OutputFormat::Text
        | OutputFormat::Ids
        | OutputFormat::Markdown => eprintln!("{rendered}"),
    }
}
