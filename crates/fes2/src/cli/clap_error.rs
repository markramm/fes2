//! What happens when argument parsing fails: the error is printed as JSON when the caller asked
//! for JSON output, and as clap's own message otherwise.
//!
//! Also rewrites a bare `fes query --has-meta <text>` before parsing, so that the text is read as
//! search terms and not as the flag's value.

use crate::cli::args::OutputFormat;
use fes2_model::{ErrorCode, FesError, MetaKind};
use std::ffi::OsString;
use std::io::IsTerminal;

const QUERY_VALUE_FLAGS: &[&str] = &[
    "-C",
    "--cwd",
    "--format",
    "--mode",
    "-k",
    "--kb",
    "--exclude-kb",
    "-t",
    "--type",
    "--exclude-type",
    "--tag",
    "--exclude-tag",
    "-w",
    "--where",
    "--epistemic",
    "--meta-kind",
    "--group-by",
    "--sort",
    "--since",
    "--until",
    "--fields",
    "--limit",
    "--offset",
];

const GLOBAL_VALUE_FLAGS: &[&str] = &["-C", "--cwd", "--format"];

/// Rewrites `fes query --has-meta <non-kind>` to `--has-meta=any <non-kind>` when no other
/// positional query text is present, so bare `--has-meta` + search text (e.g. `fes query --has-meta Pass`)
/// keeps working alongside `fes query --has-meta review` and `fes query --has-meta --json`.
pub(crate) fn normalize_query_has_meta_args(raw_args: &[OsString]) -> Vec<OsString> {
    let Some(subcmd_idx) = find_subcommand_index(raw_args) else {
        return raw_args.to_vec();
    };
    let subcmd = raw_args[subcmd_idx].to_string_lossy();
    if subcmd != "query" && subcmd != "search" {
        return raw_args.to_vec();
    }

    let end_of_opts = find_query_double_dash(raw_args, subcmd_idx + 1);
    if has_query_flag(raw_args, subcmd_idx + 1, end_of_opts, "--batch") {
        return raw_args.to_vec();
    }

    let Some(has_meta_idx) = find_bare_has_meta_index(raw_args, subcmd_idx + 1, end_of_opts) else {
        return raw_args.to_vec();
    };
    let Some(next_os) = raw_args.get(has_meta_idx + 1) else {
        return raw_args.to_vec();
    };
    if has_meta_idx + 1 >= end_of_opts {
        return raw_args.to_vec();
    }
    let next = next_os.to_string_lossy();
    if next.trim().is_empty()
        || next.starts_with('-')
        || next.eq_ignore_ascii_case("any")
        || MetaKind::parse(&next).is_ok()
    {
        return raw_args.to_vec();
    }
    if has_other_positional_text(raw_args, subcmd_idx + 1, has_meta_idx + 1, end_of_opts) {
        return raw_args.to_vec();
    }

    let mut out = raw_args.to_vec();
    out[has_meta_idx] = OsString::from("--has-meta=any");
    out
}

fn find_query_double_dash(raw_args: &[OsString], start: usize) -> usize {
    let mut i = start;
    while i < raw_args.len() {
        let s = raw_args[i].to_string_lossy();
        if s == "--" {
            return i;
        }
        if QUERY_VALUE_FLAGS.contains(&s.as_ref()) {
            i += 2;
            continue;
        }
        i += 1;
    }
    raw_args.len()
}

fn has_query_flag(raw_args: &[OsString], start: usize, end: usize, target: &str) -> bool {
    let mut i = start;
    while i < end {
        let s = raw_args[i].to_string_lossy();
        if s == target {
            return true;
        }
        if QUERY_VALUE_FLAGS.contains(&s.as_ref()) {
            i += 2;
            continue;
        }
        i += 1;
    }
    false
}

fn find_subcommand_index(raw_args: &[OsString]) -> Option<usize> {
    let mut i = 1usize;
    while i < raw_args.len() {
        let s = raw_args[i].to_string_lossy();
        if s == "--" {
            return None;
        }
        if GLOBAL_VALUE_FLAGS.contains(&s.as_ref()) {
            i += 2;
            continue;
        }
        if s.starts_with('-') {
            i += 1;
            continue;
        }
        return Some(i);
    }
    None
}

fn find_bare_has_meta_index(raw_args: &[OsString], start: usize, end: usize) -> Option<usize> {
    let mut i = start;
    while i < end {
        let s = raw_args[i].to_string_lossy();
        if s == "--has-meta" {
            return Some(i);
        }
        if QUERY_VALUE_FLAGS.contains(&s.as_ref()) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

fn has_other_positional_text(
    raw_args: &[OsString],
    start: usize,
    skip_idx: usize,
    end: usize,
) -> bool {
    let mut i = start;
    while i < end {
        let s = raw_args[i].to_string_lossy();
        if s == "--has-meta" {
            i += 1;
            continue;
        }
        if QUERY_VALUE_FLAGS.contains(&s.as_ref()) {
            i += 2;
            continue;
        }
        if !s.starts_with('-') && i != skip_idx {
            return true;
        }
        i += 1;
    }
    end + 1 < raw_args.len()
}

/// Handles Clap parse errors, emitting canonical `FesError` JSON on stderr when JSON/JSONL output
/// is active (via `--json`, `--jsonl`, `--format json|jsonl`, `FES2_FORMAT`, or non-TTY stdout
/// without an explicit human format). Preserves exit `0` for `--help`/`--version`.
pub(crate) fn handle_clap_parse_error(raw_args: &[OsString], clap_err: clap::Error) -> i32 {
    if !clap_err.use_stderr() {
        if clap_err.kind() == clap::error::ErrorKind::DisplayVersion {
            let exe = crate::cli::version::current_exe_display();
            let _ = crate::write_stdout_line(&format!(
                "fes2 {} [exe={exe}]",
                crate::cli::version::CLI_VERSION_BANNER
            ));
            return 0;
        }
        let _ = clap_err.print();
        return 0;
    }
    let env_format = std::env::var("FES2_FORMAT").ok();
    let format = resolve_clap_error_format(
        raw_args,
        std::io::stdout().is_terminal(),
        env_format.as_deref(),
    );
    if let Some(err) = timeline_from_to_hint_error(raw_args) {
        crate::emit_error(&err, format);
        return 2;
    }
    if matches!(format, OutputFormat::Json | OutputFormat::Jsonl) {
        let err = clap_error_to_fes_error(&clap_err);
        crate::emit_error(&err, format);
        return 2;
    }
    let _ = clap_err.print();
    2
}

/// Detects `fes timeline --from ...` / `--to ...` and replaces clap's misleading `--format`
/// suggestion with a direct pointer to `START..END` or `--since`/`--until`.
fn timeline_from_to_hint_error(raw_args: &[OsString]) -> Option<FesError> {
    let subcmd_idx = find_subcommand_index(raw_args)?;
    if raw_args[subcmd_idx].to_string_lossy() != "timeline" {
        return None;
    }
    let mut bad_flag: Option<&str> = None;
    for arg in &raw_args[subcmd_idx + 1..] {
        let s = arg.to_string_lossy();
        if s == "--" {
            break;
        }
        if s == "--from" || s.starts_with("--from=") {
            bad_flag = Some("--from");
            break;
        }
        if s == "--to" || s.starts_with("--to=") {
            bad_flag = Some("--to");
            break;
        }
    }
    let flag = bad_flag?;
    Some(
        FesError::new(
            ErrorCode::InvalidArgument,
            format!("unexpected argument '{flag}' for `fes timeline`"),
        )
        .with_suggestion(
            "Pass a positional range `START..END` (for example `fes timeline 2045-01-01..2065-12-31`) or use `--since <DATE> --until <DATE>`.",
        ),
    )
}

pub(crate) fn resolve_clap_error_format(
    raw_args: &[OsString],
    stdout_is_tty: bool,
    env_format: Option<&str>,
) -> OutputFormat {
    let mut saw_json = false;
    let mut saw_jsonl = false;
    let mut last_human: Option<OutputFormat> = None;
    let mut i = 1usize;
    while i < raw_args.len() {
        let s = raw_args[i].to_string_lossy();
        if s == "--" {
            break;
        }
        let detected = if s == "-j" || s == "--json" {
            Some(OutputFormat::Json)
        } else if s == "--jsonl" {
            Some(OutputFormat::Jsonl)
        } else if s == "--ids" {
            Some(OutputFormat::Ids)
        } else if let Some(val) = s.strip_prefix("--format=") {
            parse_format_str(val)
        } else if s == "--format" {
            raw_args
                .get(i + 1)
                .and_then(|v| v.to_str())
                .and_then(parse_format_str)
                .inspect(|_| {
                    i += 1;
                })
        } else {
            None
        };
        if let Some(fmt) = detected {
            match fmt {
                OutputFormat::Json => saw_json = true,
                OutputFormat::Jsonl => saw_jsonl = true,
                OutputFormat::Text
                | OutputFormat::Ids
                | OutputFormat::Yaml
                | OutputFormat::Markdown
                | OutputFormat::Agent => last_human = Some(fmt),
            }
        }
        i += 1;
    }
    if saw_json {
        return OutputFormat::Json;
    }
    if saw_jsonl {
        return OutputFormat::Jsonl;
    }
    if let Some(fmt) = last_human {
        return fmt;
    }
    if let Some(fmt) = env_format.and_then(parse_format_str) {
        return fmt;
    }
    if stdout_is_tty {
        OutputFormat::Text
    } else {
        OutputFormat::Json
    }
}

fn parse_format_str(raw: &str) -> Option<OutputFormat> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "text" => Some(OutputFormat::Text),
        "json" => Some(OutputFormat::Json),
        "jsonl" => Some(OutputFormat::Jsonl),
        "ids" => Some(OutputFormat::Ids),
        "yaml" => Some(OutputFormat::Yaml),
        "markdown" | "md" => Some(OutputFormat::Markdown),
        "agent" => Some(OutputFormat::Agent),
        _ => None,
    }
}

pub(crate) fn clap_error_to_fes_error(clap_err: &clap::Error) -> FesError {
    let rendered = clap_err.render().to_string();
    let trimmed = rendered.trim();
    let stripped = trimmed.strip_prefix("error: ").unwrap_or(trimmed);
    let (message, suggestion) = if let Some((head, tail)) = stripped.split_once("\n\nUsage:") {
        let msg = head.trim();
        let sug = format!("Usage:{}", tail.trim_end());
        (
            if msg.is_empty() {
                "invalid CLI arguments".to_owned()
            } else {
                msg.to_owned()
            },
            Some(sug),
        )
    } else if stripped.starts_with("Usage:") || stripped.is_empty() {
        (
            "missing required subcommand or argument".to_owned(),
            (!stripped.is_empty()).then(|| stripped.to_owned()),
        )
    } else {
        (stripped.to_owned(), None)
    };
    let mut err = FesError::new(ErrorCode::InvalidArgument, message);
    if let Some(sug) = suggestion {
        err = err.with_suggestion(sug);
    }
    err
}

#[cfg(test)]
mod tests {
    use super::{normalize_query_has_meta_args, resolve_clap_error_format};
    use crate::cli::args::OutputFormat;
    use std::ffi::OsString;

    fn os_vec(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn resolve_clap_error_format_handles_flags_env_tty_and_double_dash() {
        assert_eq!(
            resolve_clap_error_format(&os_vec(&["fes", "query", "--bad", "--json"]), true, None),
            OutputFormat::Json
        );
        assert_eq!(
            resolve_clap_error_format(&os_vec(&["fes", "query", "--bad", "--jsonl"]), true, None),
            OutputFormat::Jsonl
        );
        assert_eq!(
            resolve_clap_error_format(
                &os_vec(&["fes", "query", "--format=json", "--bad"]),
                true,
                None
            ),
            OutputFormat::Json
        );
        assert_eq!(
            resolve_clap_error_format(
                &os_vec(&["fes", "query", "--format", "text", "--bad"]),
                false,
                Some("json")
            ),
            OutputFormat::Text
        );
        assert_eq!(
            resolve_clap_error_format(
                &os_vec(&["fes", "query", "--bad", "--format", "yaml"]),
                false,
                None
            ),
            OutputFormat::Yaml
        );
        assert_eq!(
            resolve_clap_error_format(&os_vec(&["fes", "query", "--bad"]), true, Some("json")),
            OutputFormat::Json
        );
        assert_eq!(
            resolve_clap_error_format(&os_vec(&["fes", "query", "--bad"]), false, None),
            OutputFormat::Json
        );
        assert_eq!(
            resolve_clap_error_format(&os_vec(&["fes", "query", "--bad"]), true, None),
            OutputFormat::Text
        );
        assert_eq!(
            resolve_clap_error_format(
                &os_vec(&["fes", "query", "--bad", "--", "--format", "text"]),
                false,
                None
            ),
            OutputFormat::Json
        );
        assert_eq!(
            resolve_clap_error_format(
                &os_vec(&["fes", "query", "--json", "--format", "text"]),
                false,
                None
            ),
            OutputFormat::Json
        );
    }

    #[test]
    fn normalize_query_has_meta_preserves_kinds_and_bare_search_terms() {
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&["fes", "query", "--has-meta", "review"])),
            os_vec(&["fes", "query", "--has-meta", "review"])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&["fes", "query", "--has-meta", "--json"])),
            os_vec(&["fes", "query", "--has-meta", "--json"])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&["fes", "query", "--has-meta", "Pass"])),
            os_vec(&["fes", "query", "--has-meta=any", "Pass"])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&["fes", "query", "--has-meta", ""])),
            os_vec(&["fes", "query", "--has-meta", ""])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&[
                "fes",
                "query",
                "--batch",
                "--has-meta",
                "not-a-kind"
            ])),
            os_vec(&["fes", "query", "--batch", "--has-meta", "not-a-kind"])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&[
                "fes",
                "query",
                "--where",
                "--",
                "--has-meta",
                "Pass"
            ])),
            os_vec(&["fes", "query", "--where", "--", "--has-meta=any", "Pass"])
        );
        assert_eq!(
            normalize_query_has_meta_args(&os_vec(&[
                "fes",
                "query",
                "term",
                "--has-meta",
                "not-a-kind"
            ])),
            os_vec(&["fes", "query", "term", "--has-meta", "not-a-kind"])
        );
    }
}
