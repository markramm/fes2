//! Reading frontmatter values and list items for the slots a protocol binding names.

use serde_json::{Map as JsonMap, Value as JsonValue};
use std::collections::BTreeMap;

pub(crate) fn json_val_to_str(val: &JsonValue) -> Option<String> {
    match val {
        JsonValue::String(s) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        JsonValue::Number(n) => Some(n.to_string()),
        JsonValue::Bool(b) => Some(b.to_string()),
        JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
    }
}

pub(crate) fn each_item_slot(
    list_field: &str,
    obj: &JsonMap<String, JsonValue>,
    idx: usize,
) -> String {
    if let Some(item_id) = obj
        .get("id")
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!("{list_field}[{item_id}]")
    } else {
        format!("{list_field}[{idx}]")
    }
}

pub(crate) fn item_matches_when(
    obj: &JsonMap<String, JsonValue>,
    when: &BTreeMap<String, JsonValue>,
) -> bool {
    for (k, expected) in when {
        let Some(actual) = obj.get(k) else {
            return false;
        };
        let matched = match (expected, actual) {
            (JsonValue::String(e), JsonValue::String(a)) => a.trim().eq_ignore_ascii_case(e.trim()),
            (
                JsonValue::Null
                | JsonValue::Bool(_)
                | JsonValue::Number(_)
                | JsonValue::String(_)
                | JsonValue::Array(_)
                | JsonValue::Object(_),
                JsonValue::Null
                | JsonValue::Bool(_)
                | JsonValue::Number(_)
                | JsonValue::String(_)
                | JsonValue::Array(_)
                | JsonValue::Object(_),
            ) => actual == expected,
        };
        if !matched {
            return false;
        }
    }
    true
}

pub(crate) fn field_as_str(fields: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    match fields.get(key) {
        Some(JsonValue::String(s)) => {
            let t = s.trim();
            (!t.is_empty()).then(|| t.to_owned())
        }
        Some(JsonValue::Number(n)) => Some(n.to_string()),
        Some(JsonValue::Bool(b)) => Some(b.to_string()),
        Some(JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_)) | None => None,
    }
}

pub(crate) fn field_as_f64(fields: &BTreeMap<String, JsonValue>, key: &str) -> Option<f64> {
    match fields.get(key) {
        Some(JsonValue::Number(n)) => n.as_f64(),
        Some(JsonValue::String(s)) => s.trim().parse::<f64>().ok(),
        Some(JsonValue::Null | JsonValue::Bool(_) | JsonValue::Array(_) | JsonValue::Object(_))
        | None => None,
    }
}

pub(crate) fn field_as_string_list(fields: &BTreeMap<String, JsonValue>, key: &str) -> Vec<String> {
    match fields.get(key) {
        Some(JsonValue::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                JsonValue::String(s) => {
                    let t = s.trim();
                    (!t.is_empty()).then(|| t.to_owned())
                }
                JsonValue::Number(n) => Some(n.to_string()),
                JsonValue::Bool(b) => Some(b.to_string()),
                JsonValue::Null | JsonValue::Array(_) | JsonValue::Object(_) => None,
            })
            .collect(),
        Some(JsonValue::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Vec::new()
            } else {
                vec![t.to_owned()]
            }
        }
        Some(JsonValue::Number(n)) => vec![n.to_string()],
        Some(JsonValue::Null | JsonValue::Bool(_) | JsonValue::Object(_)) | None => Vec::new(),
    }
}

pub(crate) fn resolve_slot_or_literal_opt<'a, F>(
    spec_val: Option<&str>,
    get: &F,
    default_lit: &str,
) -> String
where
    F: Fn(&str) -> Option<&'a JsonValue>,
{
    let Some(sv) = spec_val else {
        return default_lit.to_owned();
    };
    if let Some(JsonValue::String(s)) = get(sv) {
        let t = s.trim();
        if !t.is_empty() {
            return t.to_owned();
        }
    }
    sv.trim().to_owned()
}

pub(crate) fn scale_to_micros(val: f64) -> i64 {
    if val.is_nan() {
        return 0;
    }
    let scaled = (val * 1_000_000.0).round();
    if scaled.is_nan() {
        return 0;
    }
    if scaled == f64::INFINITY || scaled >= i64::MAX as f64 {
        return i64::MAX;
    }
    if scaled == f64::NEG_INFINITY || scaled <= i64::MIN as f64 {
        return i64::MIN;
    }
    scaled as i64
}
