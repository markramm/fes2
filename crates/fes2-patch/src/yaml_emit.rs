use std::collections::BTreeMap;

const YAML_11_AMBIGUOUS_LITERALS: &[&str] = &[
    "y", "n", "yes", "no", "true", "false", "on", "off", "null", "~", ".inf", "-.inf", "+.inf",
    ".nan",
];

fn double_quote_yaml(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len() + 4);
    escaped.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => escaped.push_str(&format!("\\u{:04x}", u32::from(c))),
            _ => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

/// Emits a string scalar safely across both YAML 1.1 and YAML 1.2 parsers (ADR-0001 §3).
pub fn format_yaml_scalar(s: &str) -> String {
    if needs_double_quoting(s) {
        double_quote_yaml(s)
    } else {
        s.to_owned()
    }
}

/// Emits a YAML mapping key safely across both YAML 1.1 and YAML 1.2 parsers.
pub fn format_yaml_key(key: &str) -> String {
    if needs_double_quoting(key)
        || key.chars().any(char::is_whitespace)
        || key.contains('\\')
        || key.starts_with(['+', '.'])
    {
        double_quote_yaml(key)
    } else {
        key.to_owned()
    }
}

fn needs_double_quoting(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    if s.trim() != s {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if YAML_11_AMBIGUOUS_LITERALS.contains(&lower.as_str()) {
        return true;
    }
    // Leading zero sequence numbers ("0005"), pure numbers ("42", "-3.14"), or ISO dates ("2026-12-16")
    if s.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_digit() || b == b'+' || b == b'-' || b == b'.')
        && (s.parse::<f64>().is_ok()
            || s.starts_with('0')
            || looks_like_iso_date(s)
            || s.starts_with('-'))
    {
        return true;
    }
    for ch in s.chars() {
        if ch.is_control()
            || matches!(
                ch,
                ':' | '#'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | ','
                    | '&'
                    | '*'
                    | '!'
                    | '|'
                    | '>'
                    | '\''
                    | '"'
                    | '%'
                    | '@'
                    | '`'
                    | '?'
            )
        {
            return true;
        }
    }
    false
}

fn looks_like_iso_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

/// Formats a `key: value` top-level frontmatter entry with newline.
pub fn format_yaml_top_level_field(
    key: &str,
    value: &serde_json::Value,
    newline: &str,
    inline_comment: Option<&str>,
) -> String {
    let rendered_key = format_yaml_key(key);
    let comment = inline_comment.unwrap_or("");
    match value {
        serde_json::Value::Null => format!("{rendered_key}: null{comment}{newline}"),
        serde_json::Value::Bool(b) => format!("{rendered_key}: {b}{comment}{newline}"),
        serde_json::Value::Number(n) => format!("{rendered_key}: {n}{comment}{newline}"),
        serde_json::Value::String(s) => {
            format!(
                "{rendered_key}: {}{comment}{newline}",
                format_yaml_scalar(s)
            )
        }
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                format!("{rendered_key}: []{comment}{newline}")
            } else {
                let mut out = format!("{rendered_key}:{newline}");
                for item in items {
                    let rendered = format_yaml_inline_value(item);
                    out.push_str(&format!("  - {rendered}{newline}"));
                }
                out
            }
        }
        serde_json::Value::Object(map) => {
            if map.is_empty() {
                format!("{rendered_key}: {{}}{comment}{newline}")
            } else {
                let mut out = format!("{rendered_key}:{newline}");
                for (k, v) in map {
                    out.push_str(&format!(
                        "  {}: {}{newline}",
                        format_yaml_key(k),
                        format_yaml_inline_value(v)
                    ));
                }
                out
            }
        }
    }
}

pub(crate) fn format_yaml_inline_value(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_owned(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => format_yaml_scalar(s),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
        }
    }
}

/// Parameters for rendering a brand-new Markdown entry (`ADR-0006` <=6-arg struct pattern).
pub struct NewEntrySpec<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub entry_type: &'a str,
    pub summary: Option<&'a str>,
    pub tags: &'a [String],
    pub fields: &'a BTreeMap<String, serde_json::Value>,
    pub body: &'a str,
}

/// Renders a clean new Markdown entry without emitting empty/null placeholder keys (ADR-0001 Principle 2).
pub fn create_entry_markdown(spec: &NewEntrySpec<'_>) -> String {
    let nl = "\n";
    let mut out = String::from("---\n");
    out.push_str(&format_yaml_top_level_field(
        "id",
        &serde_json::Value::String(spec.id.to_owned()),
        nl,
        None,
    ));
    out.push_str(&format_yaml_top_level_field(
        "title",
        &serde_json::Value::String(spec.title.to_owned()),
        nl,
        None,
    ));
    out.push_str(&format_yaml_top_level_field(
        "type",
        &serde_json::Value::String(spec.entry_type.to_owned()),
        nl,
        None,
    ));
    if let Some(sum) = spec.summary.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format_yaml_top_level_field(
            "summary",
            &serde_json::Value::String(sum.to_owned()),
            nl,
            None,
        ));
    }
    for (k, v) in spec.fields {
        if matches!(v, serde_json::Value::Null) {
            continue;
        }
        out.push_str(&format_yaml_top_level_field(k, v, nl, None));
    }
    if !spec.tags.is_empty() {
        let arr = spec
            .tags
            .iter()
            .cloned()
            .map(serde_json::Value::String)
            .collect();
        out.push_str(&format_yaml_top_level_field(
            "tags",
            &serde_json::Value::Array(arr),
            nl,
            None,
        ));
    }
    out.push_str("---\n\n");
    let trimmed_body = spec.body.trim_matches('\n');
    if trimmed_body.is_empty() {
        out.push_str(&format!("# {}\n", spec.title));
    } else if trimmed_body.starts_with("# ") {
        out.push_str(trimmed_body);
        out.push('\n');
    } else {
        out.push_str(&format!("# {}\n\n{trimmed_body}\n", spec.title));
    }
    out
}
