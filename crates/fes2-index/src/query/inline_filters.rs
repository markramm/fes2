//! Notes for inline `field:value` text in a query. It is searched as plain text, so a reply that
//! says nothing would pass a full-text match off as a filtered one.

use crate::query::validate::is_known_plain_field;
use crate::SqliteIndex;
use fes2_model::{FesError, KbSchema, ReadScope};
use std::collections::BTreeMap;

/// Returns one note per inline filter in `text`, naming the parameters that would apply it.
pub(crate) fn inline_filter_notes(
    index: &SqliteIndex,
    searched: &[String],
    scope: &ReadScope,
    schemas: Option<&BTreeMap<&str, &KbSchema>>,
    text: &str,
) -> Result<Vec<String>, FesError> {
    let mut notes = Vec::new();
    for token in split_unquoted_whitespace(text) {
        let Some((field, value)) = split_inline_filter(token) else {
            continue;
        };
        if scope.contains(field) {
            continue; // `kb:id` names an entry.
        }
        let hint = match field {
            "type" | "entry_type" => format!(
                "use `-t {}` (`entry_type` over MCP and HTTP)",
                shell_word(value)
            ),
            "tag" | "tags" => format!(
                "use `--tag {}` (`tag` over MCP and HTTP)",
                shell_word(value)
            ),
            _ if is_known_plain_field(index, searched, schemas, field)? => format!(
                "use `--where {}` (`where` over MCP and HTTP)",
                shell_word(&format!("{field}={value}"))
            ),
            _ => continue,
        };
        notes.push(format!("{token} (searched as text, not a filter; {hint})"));
    }
    Ok(notes)
}

/// Splits on whitespace outside double quotes, so a quoted phrase stays in one piece.
fn split_unquoted_whitespace(text: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    text.split(move |c: char| {
        quoted ^= c == '"';
        c.is_whitespace() && !quoted
    })
    .filter(|token| !token.is_empty())
}

/// Splits `field:value`, or returns `None` for a phrase, a URL, `field: value`, or `a::b`.
fn split_inline_filter(token: &str) -> Option<(&str, &str)> {
    let (field, raw) = token.split_once(':')?;
    let field_ok = field.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && field
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !field_ok || raw.starts_with("//") || raw.starts_with(':') {
        return None;
    }
    let value = raw.trim_matches('"').trim();
    (!value.is_empty()).then_some((field, value))
}

/// Quotes a value for the shell when it holds anything but plain word characters.
fn shell_word(raw: &str) -> String {
    let plain = raw
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | ':' | '=' | '@' | '+'));
    if plain {
        raw.to_owned()
    } else {
        format!("'{}'", raw.replace('\'', r"'\''"))
    }
}
