//! Reads YAML 1.2 (Core Schema) into `serde_json::Value` or any `Deserialize` type, and writes
//! values back as block-style YAML.
//!
//! Parsing goes through `crate::yaml12`, which is built on `yaml-rust2`. Every crate therefore
//! shares one YAML stack with `serde_json::Value` as the only dynamic value type, and none
//! needs `serde_yaml` or its unmaintained C dependency `unsafe-libyaml`.

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map, Value};
use std::fmt::Write as _;

/// Parses a YAML 1.2 document into a `serde_json::Value`.
pub fn parse_value(raw: &str) -> Result<Value, String> {
    if raw.trim().is_empty() {
        return Ok(Value::Null);
    }
    crate::yaml12::parse_yaml12_value(raw).map_err(|err| err.to_string())
}

/// Deserializes a YAML 1.2 string into any `serde::Deserialize` type `T`.
pub fn from_str<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    let val = parse_value(raw)?;
    match serde_json::from_value(val.clone()) {
        Ok(parsed) => Ok(parsed),
        Err(err) if val.is_null() => {
            serde_json::from_value(Value::Object(Map::new())).map_err(|_| err.to_string())
        }
        Err(err) => Err(err.to_string()),
    }
}

/// Deserializes UTF-8 YAML 1.2 bytes into any `serde::Deserialize` type `T`.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    let raw = std::str::from_utf8(bytes).map_err(|err| format!("invalid UTF-8 YAML: {err}"))?;
    from_str(raw)
}

/// Serializes any `serde::Serialize` value into clean YAML 1.2 block syntax.
pub fn to_string<T: Serialize>(value: &T) -> Result<String, String> {
    let val = serde_json::to_value(value).map_err(|err| err.to_string())?;
    let mut out = String::new();
    write_yaml_value(&val, 0, false, &mut out);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn write_yaml_value(val: &Value, indent: usize, inline_prefix: bool, out: &mut String) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => write_yaml_string(s, out),
        Value::Array(items) => write_yaml_array(items, indent, inline_prefix, out),
        Value::Object(map) => write_yaml_object(map, indent, inline_prefix, out),
    }
}

fn write_yaml_array(items: &[Value], indent: usize, inline_prefix: bool, out: &mut String) {
    if items.is_empty() {
        out.push_str("[]");
        return;
    }
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 || inline_prefix {
            out.push('\n');
            push_indent(indent, out);
        }
        out.push('-');
        match item {
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
                out.push(' ');
                write_yaml_value(item, indent + 2, false, out);
            }
            Value::Array(sub) if sub.is_empty() => out.push_str(" []"),
            Value::Object(sub) if sub.is_empty() => out.push_str(" {}"),
            Value::Array(_) => {
                write_yaml_value(item, indent + 2, true, out);
            }
            Value::Object(sub) => {
                out.push(' ');
                write_yaml_object_inline_first(sub, indent + 2, out);
            }
        }
    }
}

fn write_yaml_object(
    map: &Map<String, Value>,
    indent: usize,
    inline_prefix: bool,
    out: &mut String,
) {
    if map.is_empty() {
        out.push_str("{}");
        return;
    }
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 || inline_prefix {
            out.push('\n');
            push_indent(indent, out);
        }
        write_yaml_map_entry(k, v, indent, out);
    }
}

fn write_yaml_object_inline_first(map: &Map<String, Value>, indent: usize, out: &mut String) {
    for (idx, (k, v)) in map.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
            push_indent(indent, out);
        }
        write_yaml_map_entry(k, v, indent, out);
    }
}

fn write_yaml_map_entry(key: &str, val: &Value, indent: usize, out: &mut String) {
    write_yaml_string(key, out);
    out.push(':');
    match val {
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            out.push(' ');
            write_yaml_value(val, indent + 2, false, out);
        }
        Value::Array(sub) if sub.is_empty() => out.push_str(" []"),
        Value::Object(sub) if sub.is_empty() => out.push_str(" {}"),
        Value::Array(_) | Value::Object(_) => {
            write_yaml_value(val, indent + 2, true, out);
        }
    }
}

fn push_indent(indent: usize, out: &mut String) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn write_yaml_string(s: &str, out: &mut String) {
    if is_safe_plain_yaml_scalar(s) {
        out.push_str(s);
        return;
    }
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn is_safe_plain_yaml_scalar(s: &str) -> bool {
    if s.is_empty() || s.trim() != s {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "null"
            | "~"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | ".inf"
            | "+.inf"
            | "-.inf"
            | ".nan"
            | "y"
            | "n"
    ) {
        return false;
    }
    if looks_numeric(s) {
        return false;
    }
    let Some(first) = s.chars().next() else {
        return false;
    };
    if matches!(
        first,
        '-' | '?'
            | ':'
            | ','
            | '['
            | ']'
            | '{'
            | '}'
            | '#'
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
            | '+'
            | '.'
    ) {
        return false;
    }
    if s.ends_with(':') || s.contains(": ") || s.contains(" #") || s.contains("\t") {
        return false;
    }
    for ch in s.chars() {
        if ch.is_control() || matches!(ch, '[' | ']' | '{' | '}' | ',' | '"' | '\'' | '\\') {
            return false;
        }
    }
    true
}

fn looks_numeric(s: &str) -> bool {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    if body.starts_with("0x")
        || body.starts_with("0X")
        || body.starts_with("0o")
        || body.starts_with("0O")
        || body.starts_with("0b")
        || body.starts_with("0B")
    {
        return true;
    }
    s.parse::<i64>().is_ok() || s.parse::<f64>().is_ok()
}

#[cfg(test)]
mod tests {
    use super::{from_str, parse_value, to_string};
    use serde_json::{json, Value};

    #[test]
    fn yaml_roundtrips_special_scalars_collections_and_nested_maps() {
        let sample = json!({
            "plain": "hello-world",
            "empty": "",
            "bool_str": "true",
            "yes_str": "yes",
            "num_str": "012",
            "float_str": "1.0",
            "special": "a: b # not comment",
            "multiline": "line 1\nline 2\ttab",
            "actual_bool": true,
            "actual_null": null,
            "actual_int": 42,
            "empty_list": [],
            "empty_map": {},
            "items": [
                { "id": "a", "tags": ["x", "y"] },
                { "id": "b", "nested": { "k:1": "v:2" } }
            ]
        });
        let rendered = to_string(&sample).expect("render yaml");
        let parsed: Value = from_str(&rendered).expect("reparse yaml");
        assert_eq!(parsed, sample, "rendered:\n{rendered}");
        assert_eq!(parse_value("").unwrap(), Value::Null);
    }
}
