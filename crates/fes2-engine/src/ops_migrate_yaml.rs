use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) fn split_frontmatter_bytes(raw: &[u8]) -> (&[u8], &[u8], &[u8], usize) {
    let after_bom = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let open_len = if after_bom.starts_with(b"---\n") {
        4
    } else if after_bom.starts_with(b"---\r\n") {
        5
    } else {
        return (b"", b"\n", raw, 0);
    };
    let rest = &after_bom[open_len..];
    if let Some((fm_end, close_end, sep)) = find_closing_fence(rest) {
        let fm_total = (raw.len() - after_bom.len()) + open_len + close_end;
        return (&rest[..fm_end], sep, &rest[close_end..], fm_total);
    }
    (b"", b"\n", raw, 0)
}

fn find_closing_fence(rest: &[u8]) -> Option<(usize, usize, &[u8])> {
    if let Some(after) = rest.strip_prefix(b"---") {
        if after.is_empty() {
            return Some((0, 3, b"\n"));
        }
        if after.starts_with(b"\n") {
            return Some((0, 4, b"\n"));
        }
        if after.starts_with(b"\r\n") {
            return Some((0, 5, b"\r\n"));
        }
    }
    let mut pos = 0usize;
    while pos < rest.len() {
        let rel_nl = rest[pos..].iter().position(|&b| b == b'\n')?;
        let line_end = pos + rel_nl;
        let fm_end = if line_end > 0 && rest[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        let after_nl = &rest[line_end + 1..];
        if let Some(after_dash) = after_nl.strip_prefix(b"---") {
            if after_dash.is_empty() {
                return Some((fm_end, line_end + 4, b"\n"));
            }
            if after_dash.starts_with(b"\n") {
                return Some((fm_end, line_end + 5, b"\n"));
            }
            if after_dash.starts_with(b"\r\n") {
                return Some((fm_end, line_end + 6, b"\r\n"));
            }
        }
        pos = line_end + 1;
    }
    None
}

pub(crate) fn has_yaml_alias_or_anchor(fm_str: &str) -> bool {
    for line in fm_str.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(candidate) = trimmed
            .split_once(':')
            .map(|(_, rhs)| rhs.trim_start())
            .or_else(|| trimmed.strip_prefix("- ").map(str::trim_start))
        else {
            continue;
        };
        if let Some(tok) = candidate.split_whitespace().next() {
            if (tok.starts_with('&') || tok.starts_with('*'))
                && tok.len() > 1
                && tok[1..]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return true;
            }
        }
    }
    false
}

pub(crate) fn parse_yaml_frontmatter(
    fm_str: &str,
    rel_path: &Path,
) -> Result<BTreeMap<String, Value>, FesError> {
    if fm_str.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut yaml_val: serde_yaml::Value = serde_yaml::from_str(fm_str).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("YAML syntax error in '{}': {e}", rel_path.display()),
        )
    })?;
    let _ = yaml_val.apply_merge();
    match yaml_to_json(&yaml_val) {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => Ok(map.into_iter().collect()),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("frontmatter in '{}' is not a mapping", rel_path.display()),
            ))
        }
    }
}

/// Parses frontmatter strictly under the YAML 1.2 core schema -> JCS JSON mapping (rejecting
/// non-finite floats `.inf`/`-.inf`/`.nan` cleanly instead of coercing them to strings).
pub(crate) fn parse_yaml_frontmatter_jcs(
    fm_str: &str,
    rel_path: &Path,
) -> Result<BTreeMap<String, Value>, FesError> {
    if fm_str.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut yaml_val: serde_yaml::Value = serde_yaml::from_str(fm_str).map_err(|e| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("YAML syntax error in '{}': {e}", rel_path.display()),
        )
    })?;
    let _ = yaml_val.apply_merge();
    match fes2_model::yaml_value_to_jcs_json(&yaml_val)? {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => Ok(map.into_iter().collect()),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("frontmatter in '{}' is not a mapping", rel_path.display()),
            ))
        }
    }
}

pub(crate) fn yaml_to_json_map(val: &serde_yaml::Value) -> Option<serde_json::Map<String, Value>> {
    match yaml_to_json(val) {
        Value::Object(map) => Some(map),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            None
        }
    }
}

pub(crate) fn yaml_to_json(val: &serde_yaml::Value) -> Value {
    match val {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(*b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                Value::Number(u.into())
            } else if let Some(f) = n.as_f64().and_then(serde_json::Number::from_f64) {
                Value::Number(f)
            } else {
                Value::String(n.to_string())
            }
        }
        serde_yaml::Value::String(s) => Value::String(s.clone()),
        serde_yaml::Value::Sequence(seq) => Value::Array(seq.iter().map(yaml_to_json).collect()),
        serde_yaml::Value::Mapping(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map {
                obj.insert(yaml_key_to_string(k), yaml_to_json(v));
            }
            Value::Object(obj)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(&tagged.value),
    }
}

fn yaml_key_to_string(key: &serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::String(s) => s.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(n) => n.to_string(),
        serde_yaml::Value::Null => "null".to_owned(),
        serde_yaml::Value::Sequence(_)
        | serde_yaml::Value::Mapping(_)
        | serde_yaml::Value::Tagged(_) => serde_yaml::to_string(key)
            .unwrap_or_else(|_| "key".to_owned())
            .trim()
            .to_owned(),
    }
}

pub(crate) fn json_to_yaml(val: &Value) -> serde_yaml::Value {
    match val {
        Value::Null => serde_yaml::Value::Null,
        Value::Bool(b) => serde_yaml::Value::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_yaml::Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                serde_yaml::Value::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_yaml::Value::Number(f.into())
            } else {
                serde_yaml::Value::String(n.to_string())
            }
        }
        Value::String(s) => serde_yaml::Value::String(s.clone()),
        Value::Array(arr) => serde_yaml::Value::Sequence(arr.iter().map(json_to_yaml).collect()),
        Value::Object(obj) => {
            let mut map = serde_yaml::Mapping::new();
            for (k, v) in obj {
                map.insert(serde_yaml::Value::String(k.clone()), json_to_yaml(v));
            }
            serde_yaml::Value::Mapping(map)
        }
    }
}

const UNIVERSAL_FIELDS: &[&str] = &["id", "title", "type", "summary", "tags", "aliases"];

pub(crate) fn serialize_entry_bytes(
    clean_fm: &BTreeMap<String, Value>,
    sep: &[u8],
    body_bytes: &[u8],
) -> Result<(Vec<u8>, usize), FesError> {
    let mut mapping = serde_yaml::Mapping::new();
    for key in UNIVERSAL_FIELDS {
        if let Some(val) = clean_fm.get(*key) {
            mapping.insert(
                serde_yaml::Value::String((*key).to_owned()),
                json_to_yaml(val),
            );
        }
    }
    for (k, v) in clean_fm {
        if !UNIVERSAL_FIELDS.contains(&k.as_str()) {
            mapping.insert(serde_yaml::Value::String(k.clone()), json_to_yaml(v));
        }
    }
    let raw_yaml = serde_yaml::to_string(&serde_yaml::Value::Mapping(mapping)).map_err(|e| {
        FesError::new(
            ErrorCode::IoError,
            format!("YAML serialization failed: {e}"),
        )
    })?;
    let trimmed_yaml = raw_yaml
        .strip_prefix("---\n")
        .unwrap_or(&raw_yaml)
        .trim_end_matches(['\r', '\n']);

    let mut out = Vec::with_capacity(trimmed_yaml.len() + body_bytes.len() + 16);
    out.extend_from_slice(b"---\n");
    out.extend_from_slice(trimmed_yaml.as_bytes());
    out.extend_from_slice(b"\n---");
    out.extend_from_slice(sep);
    let fm_len = out.len();
    out.extend_from_slice(body_bytes);
    Ok((out, fm_len))
}

/// Cleans unset/empty optional v1 placeholder values (`null`, `""`, `[""]`, and nested empty
/// sub-fields) without disturbing real values or explicit empty containers (`[]`, `{}`).
pub(crate) fn clean_v1_optional_value(val: &Value) -> Option<Value> {
    match val {
        Value::Null => None,
        Value::String(s) => (!s.trim().is_empty()).then(|| Value::String(s.clone())),
        Value::Bool(_) | Value::Number(_) => Some(val.clone()),
        Value::Array(arr) => {
            if arr.is_empty() {
                return Some(Value::Array(Vec::new()));
            }
            let cleaned: Vec<Value> = arr.iter().filter_map(clean_v1_optional_value).collect();
            (!cleaned.is_empty()).then_some(Value::Array(cleaned))
        }
        Value::Object(map) => {
            if map.is_empty() {
                return Some(Value::Object(serde_json::Map::new()));
            }
            let mut cleaned = serde_json::Map::new();
            for (k, v) in map {
                if let Some(cv) = clean_v1_optional_value(v) {
                    cleaned.insert(k.clone(), cv);
                }
            }
            (!cleaned.is_empty()).then_some(Value::Object(cleaned))
        }
    }
}

/// Returns true when a v1 value contains empty placeholder strings or nested empty entries
/// that `clean_v1_optional_value` would omit or strip.
pub(crate) fn has_v1_empty_placeholder(val: &Value) -> bool {
    clean_v1_optional_value(val).as_ref() != Some(val)
}
