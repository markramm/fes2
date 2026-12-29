//! Escapes terminal control characters in text shown to a person, and holds the width settings
//! for text output that is not going to a terminal.
//!
//! Untrusted KB fields (titles, bodies, paths, tags, lint findings, error diagnostics) are
//! escaped before writing to `--format text`, `--format markdown`, or human stderr diagnostics.
//! Structured outputs (`--format json`, `--format jsonl`, `--format yaml`, MCP, HTTP) are left
//! byte for byte as they are.

use crate::cli::args::OutputFormat;
use fes2_model::{EntryId, FesError};
use serde_json::{json, Value};
use std::fmt::Write as _;
use std::io::IsTerminal;

/// Terminal interactivity and explicit column-width settings for text rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderOptions {
    pub is_tty: bool,
    pub columns: Option<usize>,
}

impl RenderOptions {
    /// Detects stdout TTY status via `std::io::IsTerminal` and optional `COLUMNS` override.
    pub fn detect() -> Self {
        let env_cols = std::env::var("COLUMNS").ok();
        Self::from_tty_and_columns(std::io::stdout().is_terminal(), env_cols.as_deref())
    }

    /// Deterministic constructor for unit tests and programmatic callers.
    pub fn from_tty_and_columns(is_tty: bool, columns_env: Option<&str>) -> Self {
        let columns = columns_env
            .map(str::trim)
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0);
        Self { is_tty, columns }
    }

    /// True when stdout is not a TTY and `COLUMNS` is unset, so `kb:id` handles and entry refs
    /// must never be truncated.
    pub fn is_wide_non_tty(self) -> bool {
        !self.is_tty && self.columns.is_none()
    }

    /// Character cap for compact field values when compacting is active.
    pub fn compact_field_budget(self, default_max: usize) -> usize {
        match self.columns {
            Some(cols) => cols.clamp(24, default_max),
            None => default_max,
        }
    }
}

/// Returns true for C1 control characters (`U+0080..=U+009F`, including 8-bit CSI/OSC).
pub fn is_c1_control(ch: char) -> bool {
    matches!(ch, '\u{0080}'..='\u{009F}')
}

/// Returns true for Unicode Bidirectional (BiDi) override, isolate, and mark controls.
pub fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
    )
}

/// Returns true for Unicode Line Separator (`U+2028`) and Paragraph Separator (`U+2029`).
pub fn is_unicode_line_separator(ch: char) -> bool {
    matches!(ch, '\u{2028}' | '\u{2029}')
}

fn push_escaped_control(out: &mut String, ch: char) {
    match ch {
        '\n' => out.push_str("\\n"),
        '\r' => out.push_str("\\r"),
        '\t' => out.push_str("\\t"),
        '\u{0000}'..='\u{001F}' | '\u{007F}' => {
            let code = ch as u32;
            let _ = write!(out, "\\x{code:02x}");
        }
        other => {
            let code = other as u32;
            let _ = write!(out, "\\u{{{code:04x}}}");
        }
    }
}

/// Escapes all C0 controls (including `\n`, `\r`, `\t`, `\x1b` ESC, BEL, BS, NUL), DEL (`0x7F`),
/// C1 controls (`U+0080..=U+009F`), Unicode BiDi controls, and Unicode line/paragraph separators
/// (`U+2028`, `U+2029`) for single-line terminal fields.
///
/// Escaping `\x1b` and C1 controls neutralizes CSI/OSC/SGR/hyperlink/title injection while
/// preserving normal UTF-8 prose and keeping payloads visibly inspectable.
pub fn sanitize_terminal_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\u{0000}'..='\u{001F}' | '\u{007F}')
            || is_c1_control(ch)
            || is_bidi_control(ch)
            || is_unicode_line_separator(ch)
        {
            push_escaped_control(&mut out, ch);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Escapes dangerous terminal control characters in multiline prose, bodies, and diffs.
///
/// Preserves benign `\n` and `\t` and normalizes `\r\n` to `\n`, while escaping lone `\r`
/// (preventing carriage-return line-overwrite spoofing), all other C0 controls (`\x1b`, BEL, BS,
/// NUL, etc.), DEL (`0x7F`), C1 controls (`U+0080..=U+009F`), Unicode BiDi controls, and
/// Unicode line/paragraph separators (`U+2028`, `U+2029`).
pub fn sanitize_terminal_multiline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\n' | '\t' => out.push(ch),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                    out.push('\n');
                } else {
                    out.push_str("\\r");
                }
            }
            '\u{0000}'..='\u{001F}' | '\u{007F}' => push_escaped_control(&mut out, ch),
            other
                if is_c1_control(other)
                    || is_bidi_control(other)
                    || is_unicode_line_separator(other) =>
            {
                push_escaped_control(&mut out, other);
            }
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn is_id_or_ref_field_name(key: &str) -> bool {
    matches!(
        key,
        "id" | "entry_ref"
            | "ref"
            | "target"
            | "subtask_of"
            | "subtasks"
            | "blocked_by"
            | "blocks"
            | "depends_on"
            | "depended_on_by"
            | "tracks"
            | "relates_to"
            | "related_to"
            | "supports"
            | "supported_by"
            | "contradicts"
            | "contradicted_by"
            | "supersedes"
            | "parent"
            | "children"
            | "entry_id"
            | "source_id"
            | "target_id"
            | "source_ref"
    )
}

pub(crate) fn looks_like_entry_ref(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((kb, id)) = trimmed.split_once(':') else {
        return false;
    };
    if kb.is_empty()
        || id.is_empty()
        || id.contains(':')
        || id.starts_with("//")
        || id.contains("//")
    {
        return false;
    }
    let valid_kb = kb
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    valid_kb && EntryId::parse_lenient(id).is_ok()
}

pub(crate) fn is_id_or_ref_value(key: &str, val: &Value) -> bool {
    if is_id_or_ref_field_name(key) {
        return true;
    }
    match val {
        Value::String(s) => looks_like_entry_ref(s),
        Value::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|item| item.as_str().is_some_and(looks_like_entry_ref))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => false,
    }
}

/// Renders an engine/CLI error, escaping terminal control characters in human formats while
/// keeping JSON, JSONL, and YAML payloads byte-faithful.
pub fn render_error(err: &FesError, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(&json!({ "error": err }))
            .unwrap_or_else(|_| err.to_string()),
        OutputFormat::Jsonl => {
            serde_json::to_string(&json!({ "error": err })).unwrap_or_else(|_| err.to_string())
        }
        OutputFormat::Yaml => fes2_model::yaml::to_string(&json!({ "error": err }))
            .unwrap_or_else(|_| err.to_string()),
        OutputFormat::Agent => crate::render::agent::render_agent_error(err),
        OutputFormat::Text | OutputFormat::Ids | OutputFormat::Markdown => {
            let mut out = format!(
                "error[{}]: {}",
                err.code.as_str(),
                sanitize_terminal_inline(&err.message)
            );
            for v in err.violations() {
                out.push_str(&format!(
                    "\n  - {}: {}",
                    sanitize_terminal_inline(&v.field),
                    sanitize_terminal_inline(&v.message)
                ));
                if let Some(exp) = v
                    .expected
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(&format!(" (expected: {})", sanitize_terminal_inline(exp)));
                }
            }
            if let Some(sug) = err.suggestion() {
                out.push_str(&format!("\n  hint: {}", sanitize_terminal_inline(sug)));
            }
            if !err.did_you_mean().is_empty() {
                let opts: Vec<String> = err
                    .did_you_mean()
                    .iter()
                    .map(|s| sanitize_terminal_inline(s))
                    .collect();
                out.push_str(&format!("\n  options: {}", opts.join(", ")));
            }
            if !err.candidate_kbs().is_empty() {
                let kbs: Vec<String> = err
                    .candidate_kbs()
                    .iter()
                    .map(|s| sanitize_terminal_inline(s))
                    .collect();
                out.push_str(&format!("\n  candidate KBs: {}", kbs.join(", ")));
            }
            if !err.candidate_paths().is_empty() {
                let paths: Vec<String> = err
                    .candidate_paths()
                    .iter()
                    .map(|s| sanitize_terminal_inline(s))
                    .collect();
                out.push_str(&format!("\n  candidate paths: {}", paths.join(", ")));
            }
            if !err.left_behind().is_empty() {
                let items: Vec<String> = err
                    .left_behind()
                    .iter()
                    .map(|s| sanitize_terminal_inline(s))
                    .collect();
                out.push_str(&format!("\n  left behind: {}", items.join("; ")));
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        is_id_or_ref_value, looks_like_entry_ref, sanitize_terminal_inline,
        sanitize_terminal_multiline, RenderOptions,
    };
    use serde_json::json;

    #[test]
    fn inline_escapes_csi_osc_c0_c1_del_and_bidi() {
        let csi = "\x1b[31mred\x1b[0m";
        let csi_out = sanitize_terminal_inline(csi);
        assert_eq!(csi_out, "\\x1b[31mred\\x1b[0m");
        assert!(!csi_out.contains('\x1b'));

        let osc_title = "\x1b]0;pwned\x07";
        let osc_title_out = sanitize_terminal_inline(osc_title);
        assert_eq!(osc_title_out, "\\x1b]0;pwned\\x07");
        assert!(!osc_title_out.contains('\x1b'));
        assert!(!osc_title_out.contains('\x07'));

        let osc_link = "\x1b]8;;https://evil\x1b\\click\x1b]8;;\x1b\\";
        let osc_link_out = sanitize_terminal_inline(osc_link);
        assert_eq!(
            osc_link_out,
            "\\x1b]8;;https://evil\\x1b\\click\\x1b]8;;\\x1b\\"
        );
        assert!(!osc_link_out.contains('\x1b'));

        let c1_csi = "\u{009B}2J\u{009D}0;x\u{009C}";
        let c1_out = sanitize_terminal_inline(c1_csi);
        assert_eq!(c1_out, "\\u{009b}2J\\u{009d}0;x\\u{009c}");
        assert!(!c1_out.chars().any(|c| matches!(c, '\u{0080}'..='\u{009F}')));

        let ctrl = "a\x00b\x07c\x08d\re\nf\tg\x7fh";
        assert_eq!(
            sanitize_terminal_inline(ctrl),
            "a\\x00b\\x07c\\x08d\\re\\nf\\tg\\x7fh"
        );

        let bidi =
            "safe \u{202E}txt.exe\u{202C} \u{2066}iso\u{2069} \u{200E}\u{200F}\u{061C}\u{2028}\u{2029}";
        let bidi_out = sanitize_terminal_inline(bidi);
        assert_eq!(
            bidi_out,
            "safe \\u{202e}txt.exe\\u{202c} \\u{2066}iso\\u{2069} \\u{200e}\\u{200f}\\u{061c}\\u{2028}\\u{2029}"
        );
        assert!(!bidi_out.contains('\u{202E}'));
        assert!(!bidi_out.contains('\u{2066}'));
        assert!(!bidi_out.contains('\u{2069}'));
        assert!(!bidi_out.contains('\u{2028}'));
        assert!(!bidi_out.contains('\u{2029}'));
    }

    #[test]
    fn multiline_preserves_benign_newlines_tabs_and_utf8_while_escaping_lone_cr_and_controls() {
        let prose =
            "Café 日本語 — 🔬\r\n\tindented line\nnormal\roverwrite\x1b[2J\u{009B}K\u{202E}rlo\u{2028}\u{2029}";
        let out = sanitize_terminal_multiline(prose);
        assert_eq!(
            out,
            "Café 日本語 — 🔬\n\tindented line\nnormal\\roverwrite\\x1b[2J\\u{009b}K\\u{202e}rlo\\u{2028}\\u{2029}"
        );
        assert!(!out.contains('\r'));
        assert!(!out.contains('\x1b'));
        assert!(!out.contains('\u{009B}'));
        assert!(!out.contains('\u{202E}'));
        assert!(!out.contains('\u{2028}'));
        assert!(!out.contains('\u{2029}'));
        // Idempotency: re-sanitizing produces identical output.
        assert_eq!(sanitize_terminal_multiline(&out), out);
    }

    #[test]
    fn render_options_detects_wide_non_tty_and_columns_override() {
        let non_tty_wide = RenderOptions::from_tty_and_columns(false, None);
        assert!(non_tty_wide.is_wide_non_tty());

        let non_tty_invalid_cols = RenderOptions::from_tty_and_columns(false, Some("0"));
        assert!(non_tty_invalid_cols.is_wide_non_tty());

        let non_tty_explicit_cols = RenderOptions::from_tty_and_columns(false, Some("80"));
        assert!(!non_tty_explicit_cols.is_wide_non_tty());
        assert_eq!(non_tty_explicit_cols.columns, Some(80));
        assert_eq!(non_tty_explicit_cols.compact_field_budget(120), 80);

        let tty_default = RenderOptions::from_tty_and_columns(true, None);
        assert!(!tty_default.is_wide_non_tty());
        assert_eq!(tty_default.compact_field_budget(80), 80);
    }

    #[test]
    fn ref_field_detection_recognizes_kb_handles_and_rejects_prose_and_urls() {
        assert!(looks_like_entry_ref(
            "kb:very-long-kb-entry-identifier-that-must-never-be-truncated-001"
        ));
        assert!(looks_like_entry_ref(
            "kb:nested/dir/very-long-kb-entry-identifier-002"
        ));
        assert!(!looks_like_entry_ref("https://example.com/a/b"));
        assert!(!looks_like_entry_ref("http://example.com/a/b"));
        assert!(!looks_like_entry_ref("kb:bad//path"));
        assert!(!looks_like_entry_ref("kb:../escape"));
        assert!(!looks_like_entry_ref("日本語の長い説明 — αβγδε"));
        assert!(is_id_or_ref_value("subtask_of", &json!("some-long-id")));
        assert!(is_id_or_ref_value("related_to", &json!("some-long-id")));
        assert!(is_id_or_ref_value("supports", &json!("some-long-id")));
        assert!(is_id_or_ref_value("contradicts", &json!("some-long-id")));
        assert!(is_id_or_ref_value("source_ref", &json!("some-long-id")));
        assert!(is_id_or_ref_value(
            "custom_rel",
            &json!(["kb:long-target-1", "kb:nested/long-target-2"])
        ));
        assert!(!is_id_or_ref_value(
            "repo_path",
            &json!("日本語の長い説明 — αβγδε")
        ));
    }
}
