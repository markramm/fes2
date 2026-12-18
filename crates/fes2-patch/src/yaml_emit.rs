use std::collections::BTreeMap;

const YAML_11_AMBIGUOUS_LITERALS: &[&str] = &[
    "y", "n", "yes", "no", "true", "false", "on", "off", "null", "~", ".inf", "-.inf", "+.inf",
    ".nan", "<<", "=", "---", "...",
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
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => {
                escaped.push_str(&format!("\\u{:04x}", u32::from(c)));
            }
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
    // Leading zero sequence numbers ("0005"), numeric forms ("42", "-3.14", "1_000", "+0x10"), or YAML 1.1 dates ("2026-1-5", "2026-12-16")
    if s.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_digit() || b == b'+' || b == b'-' || b == b'.')
        && (looks_like_yaml_number(s) || looks_like_yaml_date(s) || s.starts_with('-'))
    {
        return true;
    }
    for ch in s.chars() {
        if ch.is_control()
            || matches!(
                ch,
                '\u{2028}'
                    | '\u{2029}'
                    | ':'
                    | '#'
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

fn looks_like_yaml_number(s: &str) -> bool {
    if s.starts_with('0') || s.parse::<f64>().is_ok() {
        return true;
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if unsigned.starts_with('0') {
        return true;
    }
    if unsigned.contains('_')
        && unsigned
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_digit() || b == b'.')
    {
        let stripped = unsigned.replace('_', "");
        if stripped.parse::<f64>().is_ok() {
            return true;
        }
    }
    false
}

fn looks_like_yaml_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 8 || !bytes[0..4].iter().all(u8::is_ascii_digit) || bytes[4] != b'-' {
        return false;
    }
    let rest = &bytes[5..];
    let m_len = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if !(1..=2).contains(&m_len) || rest.get(m_len) != Some(&b'-') {
        return false;
    }
    let after_m = &rest[(m_len + 1)..];
    let d_len = after_m.iter().take_while(|b| b.is_ascii_digit()).count();
    if !(1..=2).contains(&d_len) {
        return false;
    }
    matches!(after_m.get(d_len), None | Some(b'T' | b't' | b' '))
}

/// Formats a `key: value` top-level frontmatter entry with newline.
pub fn format_yaml_top_level_field(
    key: &str,
    value: &serde_json::Value,
    newline: &str,
    inline_comment: Option<&str>,
) -> String {
    let mut out = String::new();
    write_yaml_map_entry(&mut out, "", key, value, newline, inline_comment);
    out
}

/// Formats a single block-sequence item (`{item_indent}- ...{newline}`) as readable block YAML,
/// recursively indenting nested objects and arrays without single-line JSON blobs.
pub(crate) fn format_yaml_block_list_item(
    value: &serde_json::Value,
    item_indent: &str,
    newline: &str,
) -> String {
    let mut out = String::new();
    write_yaml_block_list_item(&mut out, value, item_indent, newline);
    out
}

fn is_inline_yaml_value(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => true,
        serde_json::Value::Array(items) => items.is_empty(),
        serde_json::Value::Object(map) => map.is_empty(),
    }
}

fn format_inline_yaml_leaf(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => "null".to_owned(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) => format_yaml_scalar(s),
        serde_json::Value::Array(_) => "[]".to_owned(),
        serde_json::Value::Object(_) => "{}".to_owned(),
    }
}

fn sorted_object_entries(
    map: &serde_json::Map<String, serde_json::Value>,
) -> Vec<(&str, &serde_json::Value)> {
    let mut entries: Vec<(&str, &serde_json::Value)> =
        map.iter().map(|(k, v)| (k.as_str(), v)).collect();
    entries.sort_by_key(|(a, _)| *a);
    entries
}

fn write_yaml_map_entry(
    out: &mut String,
    indent: &str,
    key: &str,
    value: &serde_json::Value,
    newline: &str,
    inline_comment: Option<&str>,
) {
    let rendered_key = format_yaml_key(key);
    let comment = inline_comment.unwrap_or("");
    if is_inline_yaml_value(value) {
        let leaf = format_inline_yaml_leaf(value);
        out.push_str(&format!("{indent}{rendered_key}: {leaf}{comment}{newline}"));
        return;
    }
    out.push_str(&format!("{indent}{rendered_key}:{comment}{newline}"));
    let child_indent = format!("{indent}  ");
    match value {
        serde_json::Value::Array(items) => {
            for item in items {
                write_yaml_block_list_item(out, item, &child_indent, newline);
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in sorted_object_entries(map) {
                write_yaml_map_entry(out, &child_indent, k, v, newline, None);
            }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {}
    }
}

fn write_yaml_block_list_item(
    out: &mut String,
    value: &serde_json::Value,
    item_indent: &str,
    newline: &str,
) {
    if is_inline_yaml_value(value) {
        let leaf = format_inline_yaml_leaf(value);
        out.push_str(&format!("{item_indent}- {leaf}{newline}"));
        return;
    }
    let child_indent = format!("{item_indent}  ");
    match value {
        serde_json::Value::Object(map) => {
            let entries = sorted_object_entries(map);
            let mut iter = entries.into_iter();
            if let Some((k0, v0)) = iter.next() {
                let rk0 = format_yaml_key(k0);
                if is_inline_yaml_value(v0) {
                    let leaf0 = format_inline_yaml_leaf(v0);
                    out.push_str(&format!("{item_indent}- {rk0}: {leaf0}{newline}"));
                } else {
                    out.push_str(&format!("{item_indent}- {rk0}:{newline}"));
                    let nested_indent = format!("{child_indent}  ");
                    match v0 {
                        serde_json::Value::Array(sub_items) => {
                            for sub in sub_items {
                                write_yaml_block_list_item(out, sub, &nested_indent, newline);
                            }
                        }
                        serde_json::Value::Object(sub_map) => {
                            for (sk, sv) in sorted_object_entries(sub_map) {
                                write_yaml_map_entry(out, &nested_indent, sk, sv, newline, None);
                            }
                        }
                        serde_json::Value::Null
                        | serde_json::Value::Bool(_)
                        | serde_json::Value::Number(_)
                        | serde_json::Value::String(_) => {}
                    }
                }
            }
            for (ki, vi) in iter {
                write_yaml_map_entry(out, &child_indent, ki, vi, newline, None);
            }
        }
        serde_json::Value::Array(sub_items) => {
            out.push_str(&format!("{item_indent}-{newline}"));
            for sub in sub_items {
                write_yaml_block_list_item(out, sub, &child_indent, newline);
            }
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {}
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
