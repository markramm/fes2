//! Zero-dependency shell completion generator (`bash`, `zsh`, `fish`) via `clap::Command` introspection.

use crate::cli_args::Cli;
use crate::cli_help_guides::HELP_TOPIC_NAMES;
use clap::{Command, CommandFactory, ValueEnum};
use std::fmt::Write as _;

/// Supported shells for `fes completions <shell>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CompletionShell {
    Bash,
    Zsh,
    Fish,
}

pub(crate) fn run_completions_command(shell: CompletionShell) -> i32 {
    let script = generate_completions(shell);
    let _ = crate::write_stdout_line(&script);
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

fn visible_subcommands(cmd: &Command) -> Vec<&Command> {
    cmd.get_subcommands()
        .filter(|sc| !sc.is_hide_set())
        .collect()
}

fn collect_flag_tokens(cmd: &Command) -> Vec<String> {
    let mut out = Vec::new();
    for arg in cmd.get_arguments() {
        if arg.is_hide_set() {
            continue;
        }
        if let Some(long) = arg.get_long() {
            out.push(format!("--{long}"));
        }
        if let Some(short) = arg.get_short() {
            out.push(format!("-{short}"));
        }
    }
    out.push("--help".to_owned());
    out.push("-h".to_owned());
    out.sort();
    out.dedup();
    out
}

fn collect_subcommand_names(cmd: &Command) -> Vec<String> {
    let mut names = Vec::new();
    for sc in visible_subcommands(cmd) {
        names.push(sc.get_name().to_owned());
        for alias in sc.get_visible_aliases() {
            names.push(alias.to_owned());
        }
    }
    if cmd.get_name() == "fes2" {
        names.push("help".to_owned());
    }
    names.sort();
    names.dedup();
    names
}

fn render_bash(root: &Command) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Bash completions for fes2 / fes");
    let _ = writeln!(out, "_fes2_completions() {{");
    let _ = writeln!(out, "  local cur prev path=\"\" i word");
    let _ = writeln!(out, "  COMPREPLY=()");
    let _ = writeln!(out, "  cur=\"${{COMP_WORDS[COMP_CWORD]}}\"");
    let _ = writeln!(out, "  prev=\"${{COMP_WORDS[COMP_CWORD-1]}}\"");
    let _ = writeln!(out, "  for ((i=1; i<COMP_CWORD; i++)); do");
    let _ = writeln!(out, "    word=\"${{COMP_WORDS[i]}}\"");
    let _ = writeln!(out, "    case \"$word\" in");
    let _ = writeln!(out, "      -C|--cwd|--format) ((i++)); continue ;;");
    let _ = writeln!(out, "      -*) continue ;;");
    let _ = writeln!(out, "      *) path=\"${{path:+$path:}}$word\" ;;");
    let _ = writeln!(out, "    esac");
    let _ = writeln!(out, "  done");
    let _ = writeln!(out, "  case \"$prev\" in");
    let _ = writeln!(
        out,
        "    --format) COMPREPLY=( $(compgen -W \"text json jsonl ids yaml markdown\" -- \"$cur\") ); return 0 ;;"
    );
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "  case \"$path\" in");

    let mut cases = Vec::new();
    collect_bash_cases(root, "", &mut cases);
    for (path_key, words) in cases {
        let _ = writeln!(
            out,
            "    \"{path_key}\") COMPREPLY=( $(compgen -W \"{words}\" -- \"$cur\") ) ;;"
        );
    }
    let topics = HELP_TOPIC_NAMES.join(" ");
    let _ = writeln!(
        out,
        "    \"help\") COMPREPLY=( $(compgen -W \"topics {topics} {}\" -- \"$cur\") ) ;;",
        collect_subcommand_names(root).join(" ")
    );
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "complete -F _fes2_completions fes2 fes");
    out
}

fn collect_bash_cases(cmd: &Command, prefix: &str, out: &mut Vec<(String, String)>) {
    let mut words = collect_subcommand_names(cmd);
    words.extend(collect_flag_tokens(cmd));
    if prefix == "guide" {
        words.push("topics".to_owned());
        words.extend(HELP_TOPIC_NAMES.iter().map(|s| (*s).to_owned()));
    } else if prefix == "completions" {
        words.extend(["bash", "zsh", "fish"].into_iter().map(str::to_owned));
    }
    words.sort();
    words.dedup();
    out.push((prefix.to_owned(), words.join(" ")));

    for sc in visible_subcommands(cmd) {
        let next = if prefix.is_empty() {
            sc.get_name().to_owned()
        } else {
            format!("{prefix}:{}", sc.get_name())
        };
        collect_bash_cases(sc, &next, out);
    }
}

fn escape_zsh(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('\'', "'\\''")
        .replace(':', "\\:")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn render_zsh(root: &Command) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "#compdef fes2 fes");
    let _ = writeln!(out, "_fes2() {{");
    let _ = writeln!(
        out,
        "  local context state state_descr line\n  typeset -A opt_args\n  local -a subcommands"
    );
    let _ = writeln!(out, "  subcommands=(");
    for sc in visible_subcommands(root) {
        let about = sc.get_about().map(ToString::to_string).unwrap_or_default();
        let _ = writeln!(
            out,
            "    '{}:{}'",
            sc.get_name(),
            escape_zsh(about.lines().next().unwrap_or(""))
        );
    }
    let _ = writeln!(
        out,
        "    'help:Show command help or a built-in topic guide'"
    );
    let _ = writeln!(out, "  )");
    let _ = writeln!(
        out,
        "  _arguments -C \\\n    '-C[Working directory override]:dir:_files -/' \\\n    '--cwd[Working directory override]:dir:_files -/' \\\n    '--format[Output format]:format:(text json jsonl ids yaml markdown)' \\\n    '-j[JSON output]' '--json[JSON output]' '--jsonl[JSONL output]' '--ids[IDs output]' \\\n    '--version[Print version]' '-V[Print version]' \\\n    '1:command:->cmd' '*::arg:->args'"
    );
    let _ = writeln!(out, "  case $state in");
    let _ = writeln!(
        out,
        "    cmd) _describe -t commands 'fes2 command' subcommands ;;"
    );
    let _ = writeln!(out, "    args)");
    let _ = writeln!(out, "      case $line[1] in");
    for sc in visible_subcommands(root) {
        let mut items = collect_subcommand_names(sc);
        items.extend(collect_flag_tokens(sc));
        if sc.get_name() == "guide" {
            items.push("topics".to_owned());
            items.extend(HELP_TOPIC_NAMES.iter().map(|s| (*s).to_owned()));
        } else if sc.get_name() == "completions" {
            items.extend(["bash", "zsh", "fish"].into_iter().map(str::to_owned));
        }
        items.sort();
        items.dedup();
        let list = items
            .iter()
            .map(|s| format!("'{}'", escape_zsh(s)))
            .collect::<Vec<_>>()
            .join(" ");
        let _ = writeln!(
            out,
            "        {}) _values 'options' {list} ;;",
            sc.get_name()
        );
    }
    let topic_list = HELP_TOPIC_NAMES
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(" ");
    let _ = writeln!(
        out,
        "        help) _values 'topic' 'topics' {topic_list} ;;"
    );
    let _ = writeln!(out, "      esac ;;");
    let _ = writeln!(out, "  esac");
    let _ = writeln!(out, "}}");
    let _ = writeln!(out, "compdef _fes2 fes2 fes");
    out
}

fn escape_fish(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('\'', "\\'")
}

fn render_fish(root: &Command) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Fish completions for fes2 / fes");
    for bin in ["fes2", "fes"] {
        for arg in root.get_arguments() {
            if arg.is_hide_set() {
                continue;
            }
            emit_fish_flag(&mut out, bin, None, arg);
        }
        for sc in visible_subcommands(root) {
            let name = sc.get_name();
            let desc = sc.get_about().map(ToString::to_string).unwrap_or_default();
            let desc_line = escape_fish(desc.lines().next().unwrap_or(""));
            let _ = writeln!(
                out,
                "complete -c {bin} -n '__fish_use_subcommand' -f -a '{name}' -d '{desc_line}'"
            );
            for arg in sc.get_arguments() {
                if arg.is_hide_set() {
                    continue;
                }
                emit_fish_flag(&mut out, bin, Some(name), arg);
            }
            for child in visible_subcommands(sc) {
                let cname = child.get_name();
                let cdesc = child
                    .get_about()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "complete -c {bin} -n '__fish_seen_subcommand_from {name}' -f -a '{cname}' -d '{}'",
                    escape_fish(cdesc.lines().next().unwrap_or(""))
                );
                for carg in child.get_arguments() {
                    if carg.is_hide_set() {
                        continue;
                    }
                    emit_fish_flag(&mut out, bin, Some(cname), carg);
                }
            }
        }
        let _ = writeln!(
            out,
            "complete -c {bin} -n '__fish_use_subcommand' -f -a 'help' -d 'Show command help or a built-in topic guide'"
        );
        for topic in std::iter::once("topics").chain(HELP_TOPIC_NAMES.iter().copied()) {
            let _ = writeln!(
                out,
                "complete -c {bin} -n '__fish_seen_subcommand_from help guide' -f -a '{topic}'"
            );
        }
        for sh in ["bash", "zsh", "fish"] {
            let _ = writeln!(
                out,
                "complete -c {bin} -n '__fish_seen_subcommand_from completions' -f -a '{sh}'"
            );
        }
    }
    out
}

fn emit_fish_flag(out: &mut String, bin: &str, subcmd: Option<&str>, arg: &clap::Arg) {
    let long = arg.get_long();
    let short = arg.get_short();
    if long.is_none() && short.is_none() {
        return;
    }
    let mut line = format!("complete -c {bin}");
    if let Some(sc) = subcmd {
        let _ = write!(line, " -n '__fish_seen_subcommand_from {sc}'");
    }
    if let Some(l) = long {
        let _ = write!(line, " -l '{l}'");
    }
    if let Some(s) = short {
        let _ = write!(line, " -s '{s}'");
    }
    if let Some(help) = arg.get_help() {
        let help_s = help.to_string();
        let first = help_s.lines().next().unwrap_or("");
        if !first.is_empty() {
            let _ = write!(line, " -d '{}'", escape_fish(first));
        }
    }
    let _ = writeln!(out, "{line}");
}
