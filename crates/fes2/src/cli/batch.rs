//! `fes batch`: run many commands in one process. Each stdin line is a JSON array of arguments,
//! and each step writes one JSON result line to stdout.

use crate::cli::args::Cli;
use crate::cli::convert::into_engine_request;
use crate::cli::{clap_error, convert};
use crate::daemon::client;
use crate::render::json;
use crate::write_stdout_line;
use clap::Parser;
use fes2_engine::Engine;
use fes2_model::{ErrorCode, FesError, Outcome, Request};
use serde_json::json;
use std::io::BufRead;
use std::path::Path;

pub(crate) fn run_batch_stdin(cwd: &Path, explicit_cwd: bool) -> i32 {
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
                    json::outcome_to_json_value_with_mask(&outcome, hide_mask.as_ref());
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
) -> Result<(Option<json::EntryFieldsHideMask>, Outcome), FesError> {
    let principal = fes2_model::Principal::local(convert::resolve_actor(None));
    let normalized = clap_error::normalize_query_has_meta_args(&full_argv);
    let sub_cli =
        Cli::try_parse_from(&normalized).map_err(|ce| clap_error::clap_error_to_fes_error(&ce))?;
    refuse_dropped_global_flags(&sub_cli)?;
    let req = into_engine_request(sub_cli.command, cwd)?;
    let hide_mask = json::entry_fields_hide_mask(&req);
    if let Some(daemon_res) = client::try_execute_via_daemon(cwd, &principal, &req) {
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
        | Request::Changes(_)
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

/// A batch line runs in the outer command's directory and daemon mode. A global flag that
/// would change either is parsed and then dropped, so the step is refused instead: `-C other-kb`
/// must not write to the outer KB and report success. Output flags stay accepted: every step's
/// result is JSON whatever they say.
fn refuse_dropped_global_flags(cli: &Cli) -> Result<(), FesError> {
    let flag = if cli.cwd.is_some() {
        "-C/--cwd"
    } else if cli.no_daemon {
        "--no-daemon"
    } else {
        return Ok(());
    };
    Err(FesError::new(
        ErrorCode::InvalidArgument,
        format!("global flag `{flag}` is not supported inside a `fes batch` line"),
    )
    .with_suggestion(
        "Pass it to the outer command (`fes -C <kb> batch`, `fes --no-daemon batch`); run a separate `fes batch` for another directory.",
    ))
}
