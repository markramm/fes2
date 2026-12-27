//! Splitting a Markdown file into frontmatter and body by bytes, and reading the frontmatter as JSON values.

use crate::migrate::walk::rel_display;
use fes2_model::{ErrorCode, FesError};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) fn value_as_trimmed_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_owned()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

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

/// Parses frontmatter enforcing all ADR-0055 §3.2 strict JCS refusals while preserving YAML
/// float vs. integer number kinds for ledger `data.value` storage (#2653 N4; `value_hash` stays JCS).
pub(crate) fn parse_yaml_frontmatter_jcs(
    fm_str: &str,
    rel_path: &Path,
) -> Result<BTreeMap<String, Value>, FesError> {
    if fm_str.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let parsed = fes2_model::parse_yaml12_for_meta_value(fm_str)
        .map_err(FesError::from)
        .map_err(|e| {
            FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "YAML syntax error in '{}': {}",
                    rel_display(rel_path),
                    e.message
                ),
            )
        })?;
    match parsed {
        Value::Null => Ok(BTreeMap::new()),
        Value::Object(map) => Ok(map.into_iter().collect()),
        Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "frontmatter in '{}' is not a mapping",
                    rel_display(rel_path)
                ),
            ))
        }
    }
}
