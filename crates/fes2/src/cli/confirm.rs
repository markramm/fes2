//! The `[y/N]` prompt shown before `fes move` and `fes delete` when `--expect-hash`, `--force` and
//! `--dry-run` are all absent.
//!
//! The prompt appears only for text output on an interactive terminal. On "yes", the content hash
//! of the entry that was shown becomes the `--expect-hash` value, so the engine still refuses if
//! the file changes before the command runs. Every other caller (a pipe, `--json`, MCP, HTTP)
//! gets no prompt, and the request goes to the engine as given.

use crate::cli::args::{Commands, OutputFormat};
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_engine::Engine;
use fes2_model::{ErrorCode, FesError, GetRequest, Outcome, Principal, Request};
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

pub(crate) struct ConfirmCtx<'a> {
    pub cwd: &'a Path,
    pub explicit_cwd: bool,
    pub cache_dir: Option<&'a Path>,
    pub principal: &'a Principal,
}

/// Prompts `[y/N]` on interactive TTYs for `fes move` / `fes delete` when `--expect-hash`,
/// `--force`, and `--dry-run` were all omitted. Returns `Ok(true)` to proceed (with `expect_hash`
/// populated from the confirmed entry), or `Ok(false)` if the user declined.
pub(crate) fn maybe_confirm_destructive_command(
    cmd: &mut Commands,
    cwd: &Path,
    explicit_cwd: bool,
    format: OutputFormat,
    principal: &Principal,
) -> Result<bool, FesError> {
    let interactive = std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal()
        && matches!(format, OutputFormat::Text);
    if !interactive {
        return Ok(true);
    }
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut stderr = std::io::stderr().lock();
    let ctx = ConfirmCtx {
        cwd,
        explicit_cwd,
        cache_dir: None,
        principal,
    };
    confirm_command_with_io(cmd, &ctx, &mut reader, &mut stderr)
}

pub(crate) fn confirm_command_with_io<R: BufRead, W: Write>(
    cmd: &mut Commands,
    ctx: &ConfirmCtx<'_>,
    reader: &mut R,
    prompt_out: &mut W,
) -> Result<bool, FesError> {
    if let Commands::Move {
        id,
        new_path,
        kb,
        expect_hash,
        force: false,
        dry_run: false,
    } = cmd
    {
        if expect_hash.is_none() {
            let entry = fetch_current_entry(ctx, kb.as_deref(), id)?;
            let prompt = format!(
                "Move {} ({} -> {})? [y/N] ",
                s_in(&entry.entry_ref),
                s_in(&entry.path),
                s_in(new_path)
            );
            if read_yes_no_confirmation(reader, prompt_out, &prompt)? {
                *expect_hash = Some(entry.content_hash);
                return Ok(true);
            }
            let _ = writeln!(prompt_out, "Cancelled.");
            return Ok(false);
        }
    }
    if let Commands::Delete {
        id,
        kb,
        expect_hash,
        force: false,
        dry_run: false,
        purge_meta,
    } = cmd
    {
        if expect_hash.is_none() {
            let entry = fetch_current_entry(ctx, kb.as_deref(), id)?;
            let purge_note = if *purge_meta {
                " and permanently purge .kb/meta/ history"
            } else {
                ""
            };
            let prompt = format!(
                "Delete {} ({}){purge_note}? [y/N] ",
                s_in(&entry.entry_ref),
                s_in(&entry.path)
            );
            if read_yes_no_confirmation(reader, prompt_out, &prompt)? {
                *expect_hash = Some(entry.content_hash);
                return Ok(true);
            }
            let _ = writeln!(prompt_out, "Cancelled.");
            return Ok(false);
        }
    }
    Ok(true)
}

fn fetch_current_entry(
    ctx: &ConfirmCtx<'_>,
    kb: Option<&str>,
    id: &str,
) -> Result<fes2_model::EntryProjection, FesError> {
    let req = Request::Get(GetRequest {
        kb: kb.map(str::to_owned),
        id: id.to_owned(),
        include_fields: false,
        ..GetRequest::default()
    });
    let outcome = if ctx.cache_dir.is_none() {
        if let Some(daemon_res) = crate::daemon::client::try_execute_via_daemon(
            ctx.cwd,
            ctx.explicit_cwd,
            ctx.principal,
            &req,
        ) {
            daemon_res?
        } else {
            Engine::new(ctx.cwd)
                .with_explicit_cwd(ctx.explicit_cwd)
                .execute_as(ctx.principal, req)?
        }
    } else {
        let mut engine = Engine::new(ctx.cwd).with_explicit_cwd(ctx.explicit_cwd);
        if let Some(dir) = ctx.cache_dir {
            engine = engine.with_cache_dir(dir);
        }
        engine.execute_as(ctx.principal, req)?
    };
    if let Outcome::Entry(entry) = outcome {
        Ok(*entry)
    } else {
        Err(FesError::new(
            ErrorCode::IndexError,
            "unexpected outcome reading entry before confirmation",
        ))
    }
}

pub(crate) fn read_yes_no_confirmation<R: BufRead, W: Write>(
    reader: &mut R,
    prompt_out: &mut W,
    prompt: &str,
) -> Result<bool, FesError> {
    write!(prompt_out, "{prompt}")
        .and_then(|()| prompt_out.flush())
        .map_err(|e| FesError::new(ErrorCode::IoError, format!("failed writing prompt: {e}")))?;
    let mut line = String::new();
    let n = reader.read_line(&mut line).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed reading confirmation: {e}"),
        )
    })?;
    if n == 0 {
        return Ok(false);
    }
    let answer = line.trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "y" | "yes"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::{confirm_command_with_io, read_yes_no_confirmation, ConfirmCtx};
    use crate::cli::args::Commands;
    use fes2_engine::Engine;
    use fes2_model::{CreateRequest, InitRequest, InitTemplate, Outcome, Principal, Request};
    use std::io::Cursor;
    use tempfile::TempDir;

    #[test]
    fn yes_no_prompt_defaults_to_no_and_accepts_y_or_yes() {
        for (input, expected) in [
            ("y\n", true),
            ("YES\n", true),
            ("  Yes  \n", true),
            ("\n", false),
            ("n\n", false),
            ("no\n", false),
            ("", false),
            ("maybe\n", false),
        ] {
            let mut reader = Cursor::new(input.as_bytes());
            let mut out = Vec::new();
            let ans = read_yes_no_confirmation(&mut reader, &mut out, "Delete? [y/N] ").unwrap();
            assert_eq!(ans, expected, "input={input:?}");
            assert_eq!(String::from_utf8_lossy(&out), "Delete? [y/N] ");
        }
    }

    #[test]
    fn interactive_confirmation_populates_cas_hash_on_yes_and_cancels_on_no() {
        let tmp = TempDir::new().unwrap();
        let kb_dir = tmp.path().join("demo");
        let cache_dir = tmp.path().join("cache");

        let eng = Engine::new(tmp.path()).with_cache_dir(&cache_dir);
        eng.execute(Request::Init(InitRequest {
            dir: kb_dir.clone(),
            name: Some("demo".into()),
            template: InitTemplate::Notes,
        }))
        .unwrap();
        let created = Engine::new(&kb_dir)
            .with_explicit_cwd(true)
            .with_cache_dir(&cache_dir)
            .execute(Request::Create(CreateRequest {
                kb: Some("demo".into()),
                entry_type: "note".into(),
                id: Some("n1".into()),
                title: "Confirm Me".into(),
                summary: None,
                tags: Vec::new(),
                fields: std::collections::BTreeMap::new(),
                body: "Body.".into(),
                dry_run: false,
            }))
            .unwrap();
        let Outcome::Write(w) = created else {
            panic!("expected Write outcome");
        };
        let expected_hash = w.content_hash;

        let principal = Principal::local("tester");
        let ctx = ConfirmCtx {
            cwd: &kb_dir,
            explicit_cwd: true,
            cache_dir: Some(&cache_dir),
            principal: &principal,
        };
        let mut del_no = Commands::Delete {
            id: "n1".into(),
            kb: None,
            expect_hash: None,
            force: false,
            dry_run: false,
            purge_meta: false,
        };
        let mut out_no = Vec::new();
        let proceed_no =
            confirm_command_with_io(&mut del_no, &ctx, &mut Cursor::new(b"n\n"), &mut out_no)
                .unwrap();
        assert!(!proceed_no);
        assert!(String::from_utf8_lossy(&out_no).contains("Cancelled."));

        let mut move_yes = Commands::Move {
            id: "n1".into(),
            new_path: "renamed.md".into(),
            kb: None,
            expect_hash: None,
            force: false,
            dry_run: false,
        };
        let mut out_yes = Vec::new();
        let proceed_yes =
            confirm_command_with_io(&mut move_yes, &ctx, &mut Cursor::new(b"y\n"), &mut out_yes)
                .unwrap();
        assert!(proceed_yes);
        let Commands::Move { expect_hash, .. } = move_yes else {
            panic!("expected Move command");
        };
        assert_eq!(expect_hash.as_deref(), Some(expected_hash.as_str()));
    }
}
