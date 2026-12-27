//! Thin CLI (`fes2` and `fes` alias) transport surface over `fes2_engine::Engine`.
//!
//! Physically isolated from `rusqlite` and `fes2-patch` by Cargo workspace DAG rules (ADR-0006 §1).

mod cli_adopt;
mod cli_adopt_scan;
pub mod cli_args;
pub mod cli_artifact_args;
mod cli_batch;
mod cli_clap_error;
pub mod cli_completions;
mod cli_completions_scripts;
mod cli_confirm;
pub mod cli_convert;
pub mod cli_demo;
pub mod cli_edit;
pub mod cli_help_guides;
pub mod cli_help_layout;
mod cli_help_topics;
mod cli_library_drift;
pub mod cli_meta_args;
mod cli_meta_convert;
mod cli_meta_merge;
pub mod cli_pulse;
mod cli_pulse_render;
pub mod cli_query_args;
mod cli_query_batch;
mod cli_query_convert;
mod cli_queue_actions;
pub mod cli_queue_args;
mod cli_registry;
mod cli_schema_export;
pub mod cli_serve_args;
pub mod cli_status;
mod cli_status_render;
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
mod daemon_http_inspector_a11y;
mod daemon_http_inspector_ui;
mod daemon_http_rpc;
mod daemon_http_sse;
mod daemon_http_wire;
mod daemon_limits;
pub mod daemon_registry;
mod daemon_replay;
#[cfg(unix)]
mod daemon_unix;
pub mod daemon_watch;
mod daemon_watch_leases;
pub mod mcp;
mod mcp_args;
mod mcp_errors;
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
mod render_agent;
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
pub mod render_style;
pub mod setup_skill;
mod setup_skill_templates;

use clap::FromArgMatches;
use cli_args::{Cli, Commands, MetaSubcommand, OutputFormat, SkillSubcommand};
use cli_convert::into_engine_request;
use fes2_engine::Engine;
use fes2_model::{ErrorCode, FesError, Outcome, Request};
use render::{render_error, render_outcome_with_view, RenderView};
use std::io::{ErrorKind, IsTerminal, Write};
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
    let bin_name = render_style::invoked_bin_name(&raw_args);
    if let Some(guide) = cli_help_guides::try_intercept_help_topic(&raw_args) {
        let _ = write_stdout_line(guide);
        return 0;
    }
    let normalized_args = cli_clap_error::normalize_query_has_meta_args(&raw_args);
    let matches =
        match cli_help_layout::build_cli_command(bin_name).try_get_matches_from(&normalized_args) {
            Ok(m) => m,
            Err(clap_err) => return cli_clap_error::handle_clap_parse_error(&raw_args, clap_err),
        };
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(parsed) => parsed,
        Err(clap_err) => return cli_clap_error::handle_clap_parse_error(&raw_args, clap_err),
    };

    let stdout_is_tty = std::io::stdout().is_terminal();
    let color = render_style::should_use_color(stdout_is_tty);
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

    daemon_client::set_cli_no_daemon(cli.no_daemon);
    let transport = TransportCtx {
        cwd: &cwd,
        explicit_cwd: has_explicit_cwd,
        format,
        explicit_format,
        color,
        bin_name,
    };
    if let Some(code) = dispatch_transport_command(&cli.command, &transport) {
        return code;
    }

    execute_engine_command(cli.command, cli.verbose, &transport)
}

fn execute_engine_command(mut cmd: Commands, verbose: bool, ctx: &TransportCtx<'_>) -> i32 {
    if let Commands::Create(c) = cmd {
        if c.edit {
            let edit_ctx = cli_edit::EditCliCtx {
                cwd: ctx.cwd,
                explicit_cwd: ctx.explicit_cwd,
                format: ctx.format,
                color: ctx.color,
                bin_name: ctx.bin_name,
            };
            return cli_edit::run_create_with_edit(&edit_ctx, c);
        }
        cmd = Commands::Create(c);
    }

    let mut view = render_view_for_command(&cmd, verbose, ctx.color);
    if let Commands::Query(q) = cmd {
        if q.batch {
            return cli_query_batch::run_query_batch(
                q,
                ctx.cwd,
                ctx.explicit_cwd,
                ctx.format,
                view,
            );
        }
        cmd = Commands::Query(q);
    }
    let principal = fes2_model::Principal::local(cli_convert::resolve_actor(None));
    match cli_confirm::maybe_confirm_destructive_command(
        &mut cmd,
        ctx.cwd,
        ctx.explicit_cwd,
        ctx.format,
        &principal,
    ) {
        Ok(true) => {}
        Ok(false) => return 0,
        Err(err) => {
            emit_error(&err, ctx.format);
            return err.code.exit_category().exit_code();
        }
    }
    let request = match into_engine_request(cmd, ctx.cwd) {
        Ok(req) => req,
        Err(err) => {
            emit_error(&err, ctx.format);
            return err.code.exit_category().exit_code();
        }
    };

    view.hide_entry_fields = should_hide_entry_fields(&request);

    let get_many_fallback = if let Request::GetMany(reqs) = &request {
        (reqs.len() > 1).then(|| reqs.clone())
    } else {
        None
    };

    let exec_result = if let Some(daemon_res) =
        daemon_client::try_execute_via_daemon(ctx.cwd, &principal, &request)
    {
        daemon_res
    } else {
        Engine::new(ctx.cwd)
            .with_explicit_cwd(ctx.explicit_cwd)
            .execute_as(&principal, request)
    };
    match exec_result {
        Ok(outcome) => render_and_exit_outcome(outcome, ctx.format, view),
        Err(err) => {
            if let Some(reqs) = get_many_fallback {
                if matches!(err.code, ErrorCode::Ambiguous | ErrorCode::NotFound) {
                    return cli_query_batch::execute_get_many_tolerant(
                        &reqs,
                        &principal,
                        cli_query_batch::GetManyRunOpts {
                            cwd: ctx.cwd,
                            explicit_cwd: ctx.explicit_cwd,
                            format: ctx.format,
                            view,
                        },
                        err,
                    );
                }
            }
            emit_error(&err, ctx.format);
            err.code.exit_category().exit_code()
        }
    }
}

fn render_view_for_command(cmd: &Commands, verbose: bool, color: bool) -> RenderView {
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
                ..
            }
        ) && !verbose,
        verbose,
        color,
        terminal: render_sanitize::RenderOptions::detect(),
    }
}

fn render_and_exit_outcome(outcome: Outcome, format: OutputFormat, view: RenderView) -> i32 {
    let unreadable = outcome.unreadable_kbs();
    if !unreadable.is_empty()
        && matches!(
            format,
            OutputFormat::Text | OutputFormat::Markdown | OutputFormat::Agent
        )
    {
        let summary = format_unreadable_kbs_warning(unreadable);
        let _ = writeln!(std::io::stderr().lock(), "{summary}");
    }
    let rendered = render_outcome_with_view(&outcome, format, view);
    if !rendered.is_empty() || !matches!(format, OutputFormat::Ids | OutputFormat::Jsonl) {
        match try_write_stdout_line(&rendered) {
            Ok(true) => {}
            Ok(false) => return 0,
            Err(e) => {
                let err = FesError::new(ErrorCode::IoError, format!("failed writing output: {e}"));
                emit_error(&err, format);
                return err.code.exit_category().exit_code();
            }
        }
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

struct TransportCtx<'a> {
    cwd: &'a Path,
    explicit_cwd: bool,
    format: OutputFormat,
    explicit_format: Option<OutputFormat>,
    color: bool,
    bin_name: &'a str,
}

fn dispatch_transport_command(cmd: &Commands, ctx: &TransportCtx<'_>) -> Option<i32> {
    match cmd {
        Commands::Status(args) => Some(cli_status::run_status_command(&cli_status::StatusCliCtx {
            cwd: ctx.cwd,
            explicit_cwd: ctx.explicit_cwd,
            kb_filter: args.kb.as_deref(),
            format: ctx.format,
            color: ctx.color,
            bin_name: ctx.bin_name,
        })),
        Commands::Pulse(args) => Some(cli_pulse::run_pulse_command(&cli_pulse::PulseCliCtx {
            cwd: ctx.cwd,
            explicit_cwd: ctx.explicit_cwd,
            kb_filter: args.kb.as_deref(),
            limit: args.limit,
            oneline: args.oneline,
            stale_mins: args.stale_mins,
            expiring_mins: args.expiring_mins,
            format: ctx.format,
            color: ctx.color,
        })),
        Commands::Edit(args) => Some(cli_edit::run_edit_command(
            &cli_edit::EditCliCtx {
                cwd: ctx.cwd,
                explicit_cwd: ctx.explicit_cwd,
                format: ctx.format,
                color: ctx.color,
                bin_name: ctx.bin_name,
            },
            &args.id,
            args.kb.as_deref(),
        )),
        Commands::Complete(args) => Some(cli_completions::run_complete_command(
            ctx.cwd,
            ctx.explicit_cwd,
            args.kind,
            args.prefix.as_deref(),
            args.kb.as_deref(),
            ctx.explicit_format,
        )),
        Commands::Batch => Some(cli_batch::run_batch_stdin(ctx.cwd, ctx.explicit_cwd)),
        Commands::Adopt(args) => Some(cli_adopt::run_adopt_command(args, ctx.cwd, ctx.format)),
        Commands::Demo { dir } => Some(cli_demo::run_demo_command(
            dir.as_deref(),
            ctx.cwd,
            ctx.format,
        )),
        Commands::Mcp(args) => Some(mcp::run_mcp_stdio(
            ctx.cwd,
            &cli_convert::resolve_actor(None),
            args.read_only || mcp::env_mcp_read_only(),
        )),
        Commands::Version => Some(cli_version::run_version_command(ctx.format)),
        Commands::Guide { topic } => Some(cli_help_guides::run_guide_command(
            topic.as_deref(),
            ctx.explicit_format,
        )),
        Commands::Completions { shell } => Some(cli_completions::run_completions_command(*shell)),
        Commands::Schema {
            action: Some(cli_args::SchemaSubcommand::Export),
            ..
        } => {
            let fmt = ctx.explicit_format.unwrap_or(OutputFormat::Json);
            Some(cli_schema_export::run_schema_export_command(fmt))
        }
        Commands::Meta(MetaSubcommand::MergeDriver { base, ours, theirs }) => {
            Some(cli_meta_merge::run_meta_merge_driver(base, ours, theirs))
        }
        Commands::McpSetup { .. }
        | Commands::Skill { .. }
        | Commands::Kb { .. }
        | Commands::Library { .. }
        | Commands::Serve(_) => dispatch_setup_and_daemon(cmd, ctx),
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
        | Commands::Lint(_)
        | Commands::Migrate(_)
        | Commands::Sync { .. }
        | Commands::Health
        | Commands::Cache { .. }
        | Commands::Feedback { .. } => None,
    }
}

fn dispatch_setup_and_daemon(cmd: &Commands, ctx: &TransportCtx<'_>) -> Option<i32> {
    let cwd = ctx.cwd;
    let format = ctx.format;
    match cmd {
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
            ctx.explicit_cwd,
            format,
        )),
        Commands::Serve(serve) => Some(run_cli_serve_command(serve, cwd, format)),
        Commands::Status(_)
        | Commands::Pulse(_)
        | Commands::Edit(_)
        | Commands::Complete(_)
        | Commands::Batch
        | Commands::Adopt(_)
        | Commands::Demo { .. }
        | Commands::Mcp(_)
        | Commands::Version
        | Commands::Guide { .. }
        | Commands::Completions { .. }
        | Commands::Init { .. }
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
        | Commands::Lint(_)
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
/// `Ok(false)` is a closed pipe, which stays quiet; `Err` is any other failure, such as a full disk.
fn try_write_stdout_line(text: &str) -> std::io::Result<bool> {
    match writeln!(std::io::stdout().lock(), "{text}") {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(false),
        Err(e) => Err(e),
    }
}

fn write_stdout_line(text: &str) -> bool {
    try_write_stdout_line(text).unwrap_or(false)
}

fn emit_error(err: &FesError, format: OutputFormat) {
    let rendered = render_error(err, format);
    match format {
        OutputFormat::Json
        | OutputFormat::Jsonl
        | OutputFormat::Yaml
        | OutputFormat::Text
        | OutputFormat::Ids
        | OutputFormat::Markdown
        | OutputFormat::Agent => eprintln!("{rendered}"),
    }
}
