//! Rewrites engine error text for MCP callers, replacing CLI flags and commands with MCP names.
//!
//! Engine errors are phrased once, with CLI affordances (`--flag`, `fes <cmd>`,
//! `-k <kb>`). Over MCP those would be meaningless or misleading, so every
//! error leaving the MCP surface passes through [`sanitize_mcp_error`]:
//!
//! 1. a table of whole-phrase rewrites for compound CLI hints,
//! 2. a structural rewrite of `fes`/`fes2` command invocations into MCP tools,
//! 3. a structural rewrite of any remaining `--long-flag` into its parameter name.
//!
//! Layers 2 and 3 are generic, so a new engine hint can never leak a CLI flag or
//! command name; the `mcp_error_hygiene` contract test enforces that by
//! sanitizing every string literal in the engine sources.

use fes2_model::FesError;

/// Whole-phrase rewrites applied before the structural passes (order matters).
const PHRASES: &[(&str, &str)] = &[
    (
        "specify a selector ('^block-id', '#heading', --heading <heading>, or --block <^id>)",
        "specify 'heading' or 'block' argument",
    ),
    (
        "disambiguate with -k <kb> or ",
        "disambiguate with the 'kb' argument or ",
    ),
    (
        "specify one with -k <kb>",
        "specify one with the 'kb' argument",
    ),
    ("-k <kb>", "'kb' argument"),
    ("-m <MESSAGE>", "'message'"),
    ("`-C <dir>`", "the server working directory"),
    (", or pass --force on the CLI.", "."),
    (" (or --force on the CLI).", "."),
    (
        "Pass --source-tier 1A|1B|2 with --source <primary-ref>.",
        "Pass 'source_tier' ('1A'|'1B'|'2') with 'source_ref'.",
    ),
    (
        "fes meta log <id> --kind work-log --note \"...\"",
        "kb_meta_append(kind='work_log', note='...')",
    ),
    (
        "fes meta log <id> --kind review",
        "kb_meta_append(kind='review')",
    ),
    (
        "fes meta log --kind review",
        "kb_meta_append(kind='review')",
    ),
    (
        "fes meta sweep <id> --from-proviso <path|->",
        "kb_meta_append(kind='sweep', from_proviso={...})",
    ),
    (
        "fes queue review --approve --reviewer <other>",
        "queue_act(action='review', verdict='approved', reviewer=<other>)",
    ),
    ("fes sync --embed", "queue_act(action='sync', embed=true)"),
    ("`fes queue release ", "`queue_act(action='release') for "),
    ("`--worker ", "`worker_id="),
    (
        "Omit --keep-lease (set release_lease=true)",
        "Set release_lease=true",
    ),
    ("--mode lexical", "'mode': 'lexical'"),
    ("--force (or --replace)", "force=true"),
];

/// CLI subcommands that resolve to a read tool of the same name.
const READ_TOOLS: &[(&str, &str)] = &[
    ("get", "kb_get"),
    ("orient", "kb_orient"),
    ("query", "kb_query"),
    ("lint", "kb_lint"),
    ("section", "kb_section"),
    ("neighbors", "kb_neighbors"),
    ("patch", "kb_patch"),
    ("create", "kb_create"),
    ("move", "kb_move"),
    ("delete", "kb_delete"),
    ("sync", "queue_act(action='sync')"),
    ("commit", "queue_act(action='commit')"),
];

const QUEUE_INSPECT_SUBS: &[&str] = &[
    "board",
    "ready",
    "pulse",
    "check-ready",
    "review-queue",
    "oldest",
    "retest-due",
    "asks",
];

/// Host-side commands with no MCP equivalent (setup, registry, daemon control).
const HOST_COMMANDS: &[&str] = &[
    "artifact",
    "init",
    "kb",
    "library",
    "migrate",
    "serve",
    "mcp",
    "daemon",
    "import",
    "registry",
    "completions",
    "setup",
    "batch",
    "version",
    "demo",
    "status",
    "edit",
    "convert",
    "trust",
    "doctor",
];

/// Host commands that take a named subcommand word (e.g. `artifact ingest`, `kb list`).
const MULTI_WORD_HOST_COMMANDS: &[&str] = &["artifact", "kb", "library", "daemon", "registry"];

/// CLI flags whose MCP parameter is not simply the snake_case flag name.
const FLAG_PARAMS: &[(&str, &str)] = &[
    ("force", "force=true"),
    ("keep-lease", "release_lease=false"),
    ("no-fields", "include_fields=false"),
    ("source", "'source_ref'"),
    ("strip-section", "'strip_sections'"),
    ("worker", "'worker_id'"),
    ("max-lines", "'max_body_lines'"),
];

/// Rewrites every CLI-only affordance in `err`'s message and suggestion for MCP callers.
pub(crate) fn sanitize_mcp_error(mut err: FesError) -> FesError {
    err.message = sanitize_mcp_text(&err.message);
    if let Some(sug) = err.suggestion().map(sanitize_mcp_text) {
        err = err.with_suggestion(sug);
    }
    err
}

/// Returns `raw` with CLI flags, `fes` commands and `-k <kb>` style hints rewritten for MCP.
pub(crate) fn sanitize_mcp_text(raw: &str) -> String {
    let phrased = PHRASES
        .iter()
        .fold(raw.to_owned(), |acc, (from, to)| acc.replace(from, to));
    rewrite_long_flags(&rewrite_fes_commands(&phrased))
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn boundary_before(bytes: &[u8], i: usize) -> bool {
    i == 0 || !(is_token_byte(bytes[i - 1]) || bytes[i - 1] == b'.' || bytes[i - 1] == b'/')
}

fn word_end(s: &str, from: usize) -> usize {
    let bytes = s.as_bytes();
    if !bytes.get(from).is_some_and(u8::is_ascii_lowercase) {
        return from;
    }
    let mut j = from + 1;
    while j < bytes.len()
        && (bytes[j].is_ascii_lowercase() || bytes[j].is_ascii_digit() || bytes[j] == b'-')
    {
        j += 1;
    }
    j
}

fn flag_param(name: &str) -> String {
    FLAG_PARAMS
        .iter()
        .find(|(flag, _)| *flag == name)
        .map(|(_, param)| (*param).to_owned())
        .unwrap_or_else(|| format!("'{}'", name.replace('-', "_")))
}

fn rewrite_long_flags(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let is_flag = bytes[i] == b'-'
            && bytes.get(i + 1) == Some(&b'-')
            && bytes.get(i + 2).is_some_and(u8::is_ascii_lowercase)
            && (i == 0 || !is_token_byte(bytes[i - 1]));
        if is_flag {
            let mut end = word_end(s, i + 2);
            while end > i + 2 && bytes[end - 1] == b'-' {
                end -= 1;
            }
            let param = flag_param(&s[i + 2..end]);
            out.push_str(&param);
            i = end;
            if !param.contains('=') && s[i..].starts_with(" <") {
                if let Some(close) = s[i + 2..].find('>') {
                    let inner = &s[i + 2..i + 2 + close];
                    if !inner.is_empty()
                        && !inner.bytes().any(|b| {
                            b.is_ascii_whitespace() || b == b'\'' || b == b'"' || b == b'`'
                        })
                    {
                        i += 2 + close + 1;
                    }
                }
            }
            continue;
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Maps `fes <cmd> [sub]` at `rest` (text after the program name and a space)
/// to `(replacement, bytes consumed from rest)`.
fn command_replacement(rest: &str) -> Option<(String, usize)> {
    let w1_end = word_end(rest, 0);
    let w1 = &rest[..w1_end];
    if w1.is_empty() {
        return None;
    }
    let w2 = rest[w1_end..]
        .strip_prefix(' ')
        .map(|tail| &tail[..word_end(tail, 0)])
        .filter(|w| !w.is_empty());
    let with_w2 = |w: &str| w1_end + 1 + w.len();
    if let Some((_, tool)) = READ_TOOLS.iter().find(|(cmd, _)| *cmd == w1) {
        return Some(((*tool).to_owned(), w1_end));
    }
    match (w1, w2) {
        ("queue", Some(sub)) => {
            let tool = if QUEUE_INSPECT_SUBS.contains(&sub) {
                "queue_inspect"
            } else {
                "queue_act"
            };
            let action = sub.replace('-', "_");
            Some((format!("{tool}(action='{action}')"), with_w2(sub)))
        }
        ("queue", None) => Some(("queue_act".to_owned(), w1_end)),
        ("meta", Some(sub @ ("sweep" | "verify" | "challenge"))) => {
            Some((format!("kb_meta_append(kind='{sub}')"), with_w2(sub)))
        }
        ("meta", Some("log")) => Some(("kb_meta_append".to_owned(), with_w2("log"))),
        ("meta", _) => Some(("kb_meta_append".to_owned(), w1_end)),
        (cmd, sub) if HOST_COMMANDS.contains(&cmd) => {
            let (shown, used) = match sub {
                Some(s) if MULTI_WORD_HOST_COMMANDS.contains(&cmd) => {
                    (format!("{cmd} {s}"), with_w2(s))
                }
                _ => (cmd.to_owned(), w1_end),
            };
            Some((format!("the host command '{shown}'"), used))
        }
        _ => None,
    }
}

fn rewrite_fes_commands(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        let prog_len = if s[i..].starts_with("fes2") {
            4
        } else if s[i..].starts_with("fes") {
            3
        } else {
            0
        };
        let after = bytes.get(i + prog_len).copied();
        let glued = after.is_some_and(is_token_byte)
            || (after == Some(b'.')
                && bytes
                    .get(i + prog_len + 1)
                    .is_some_and(u8::is_ascii_alphanumeric));
        if prog_len > 0 && boundary_before(bytes, i) && !glued && after == Some(b' ') {
            let rest_start = i + prog_len;
            match command_replacement(&s[rest_start + 1..]) {
                Some((text, used)) => {
                    out.push_str(&text);
                    i = rest_start + 1 + used;
                }
                None => {
                    out.push_str("FeS2");
                    i = rest_start;
                }
            }
            continue;
        }
        let ch = s[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// True when `text` still carries a CLI-only affordance (`--flag`, `fes `, `fes2 `).
#[cfg(test)]
fn mcp_text_leaks_cli(text: &str) -> bool {
    let bytes = text.as_bytes();
    let flag = (0..bytes.len().saturating_sub(2)).any(|i| {
        bytes[i] == b'-'
            && bytes[i + 1] == b'-'
            && bytes[i + 2].is_ascii_alphabetic()
            && (i == 0 || !is_token_byte(bytes[i - 1]))
    });
    let command = |needle: &str| {
        text.match_indices(needle)
            .any(|(i, _)| boundary_before(bytes, i))
    };
    flag || command("fes ") || command("fes2 ")
}

#[cfg(test)]
mod tests {
    use super::{mcp_text_leaks_cli, sanitize_mcp_text};

    #[test]
    fn scrubs_lease_and_truncation_cli_leaks() {
        let lease = sanitize_mcp_text(
            "Active lease is held by 'alice'. Pass `--worker alice` to renew as that worker, wait for expiry, or run `fes queue release kb:t1 --force` to take over.",
        );
        assert!(!mcp_text_leaks_cli(&lease), "{lease}");
        assert!(lease.contains("worker_id=alice"), "{lease}");
        assert!(lease.contains("queue_act(action='release')"), "{lease}");

        let trunc = sanitize_mcp_text(
            "Re-read the full entry with 'fes get kb:t1' (without --max-lines) to obtain an untruncated content_hash.",
        );
        assert!(!mcp_text_leaks_cli(&trunc), "{trunc}");
        assert!(trunc.contains("kb_get"), "{trunc}");
        assert!(trunc.contains("'max_body_lines'"), "{trunc}");
    }

    #[test]
    fn rewrites_generic_flags_commands_and_keeps_product_name() {
        let t = sanitize_mcp_text(
            "Run `fes queue check-ready kb:t1`; pass --expect-hash <hash> or --keep-lease; Upgrade fes2 to match; see `fes library trust /x`; kb--h0abc.jsonl",
        );
        assert!(!mcp_text_leaks_cli(&t), "{t}");
        assert!(t.contains("queue_inspect(action='check_ready')"), "{t}");
        assert!(t.contains("'expect_hash'"), "{t}");
        assert!(t.contains("release_lease=false"), "{t}");
        assert!(t.contains("Upgrade FeS2 to match"), "{t}");
        assert!(t.contains("the host command 'library trust'"), "{t}");
        assert!(t.contains("kb--h0abc.jsonl"), "{t}");
    }

    #[test]
    fn preserves_fes_handles_and_bounds_subcommand_capture() {
        assert_eq!(
            sanitize_mcp_text("entry 'fes:task-1' in KB 'fes' not found"),
            "entry 'fes:task-1' in KB 'fes' not found"
        );
        let art = sanitize_mcp_text("before running `fes artifact ingest`");
        assert!(art.contains("the host command 'artifact ingest'"), "{art}");
        let init = sanitize_mcp_text("Run fes init to create a KB");
        assert_eq!(init, "Run the host command 'init' to create a KB");
        let qhelp = sanitize_mcp_text("fes queue --help");
        assert!(
            !qhelp.contains("__help") && !mcp_text_leaks_cli(&qhelp),
            "{qhelp}"
        );
        let strip = sanitize_mcp_text("orient --strip-section requires --cold-copy");
        assert!(
            strip.contains("'strip_sections'") && strip.contains("'cold_copy'"),
            "{strip}"
        );
    }
}
