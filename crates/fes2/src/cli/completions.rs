//! `fes completions <shell>` prints a completion script. The hidden `fes __complete <kind>
//! [prefix]` lists the matching ids, KB names, types, tags or profiles for that script.
//!
//! A failed lookup prints nothing and exits `0`, so a broken KB never breaks tab completion.

use crate::cli::args::{Cli, OutputFormat};
use crate::cli::completions_scripts::{render_bash, render_fish, render_zsh};
use crate::render::sanitize::sanitize_terminal_inline as s_in;
use clap::{Args, CommandFactory, ValueEnum};
use fes2_engine::{CompleteKind, CompleteQuery, Engine};
use fes2_model::Principal;
use serde_json::json;
use std::path::Path;

const DEFAULT_COMPLETE_LIMIT: usize = 100;

/// Supported shells for `fes completions <shell>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

/// CLI arguments for hidden `fes __complete <kind> [prefix]`.
#[derive(Debug, Args)]
pub struct CompleteArgs {
    /// Completion category (`ids`, `kbs`, `types`, `tags`, `profiles`)
    #[arg(value_enum)]
    pub kind: CliCompleteKind,
    /// Optional prefix filter
    #[arg(allow_hyphen_values = true)]
    pub prefix: Option<String>,
    /// Optional knowledge base name filter
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
}

/// Completion category accepted by hidden `fes __complete <kind> [prefix]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliCompleteKind {
    Ids,
    Kbs,
    Types,
    Tags,
    Profiles,
}

impl From<CliCompleteKind> for CompleteKind {
    fn from(kind: CliCompleteKind) -> Self {
        match kind {
            CliCompleteKind::Ids => Self::Ids,
            CliCompleteKind::Kbs => Self::Kbs,
            CliCompleteKind::Types => Self::Types,
            CliCompleteKind::Tags => Self::Tags,
            CliCompleteKind::Profiles => Self::Profiles,
        }
    }
}

pub(crate) fn run_completions_command(shell: CompletionShell) -> i32 {
    let script = generate_completions(shell);
    let _ = crate::write_stdout_line(&script);
    0
}

pub(crate) fn run_complete_command(
    cwd: &Path,
    explicit_cwd: bool,
    kind: CliCompleteKind,
    prefix: Option<&str>,
    kb: Option<&str>,
    explicit_format: Option<OutputFormat>,
) -> i32 {
    let query = CompleteQuery {
        kb,
        prefix: prefix.unwrap_or(""),
        limit: DEFAULT_COMPLETE_LIMIT,
    };
    let principal = Principal::local(crate::cli::convert::resolve_actor(None));
    let engine = Engine::new(cwd).with_explicit_cwd(explicit_cwd);
    let candidates = match engine.complete_candidates_as(&principal, kind.into(), &query) {
        Ok(items) => items,
        Err(_) => return 0,
    };
    if matches!(explicit_format, Some(OutputFormat::Json)) {
        let arr: Vec<_> = candidates
            .iter()
            .map(|c| {
                json!({
                    "value": c.value,
                    "description": c.description,
                })
            })
            .collect();
        let text = serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_owned());
        let _ = crate::write_stdout_line(&text);
        return 0;
    }
    for cand in candidates {
        let val = s_in(&cand.value);
        let line = match cand
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            Some(desc) => format!("{val}\t{}", s_in(desc)),
            None => val,
        };
        if !crate::write_stdout_line(&line) {
            return 0;
        }
    }
    0
}

pub fn generate_completions(shell: CompletionShell) -> String {
    let mut cmd = Cli::command();
    cmd.build();
    match shell {
        CompletionShell::Bash => render_bash(&cmd),
        CompletionShell::Zsh => render_zsh(&cmd),
        CompletionShell::Fish => render_fish(&cmd),
    }
}
