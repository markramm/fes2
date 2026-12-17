use crate::document::ParsedEntry;
use fes2_model::{
    ErrorCode, FesError, MetaAnchorTarget, MetaKind, MetaRecord, SupersededLayerIndex,
    VerificationStatus,
};

pub fn compute_blake3_hex(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

/// Collapses runs of ASCII whitespace (`' '`, `'\t'`, `'\r'`, `'\n'`) to a single `' '` and trims ends.
pub fn collapse_ascii_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_space = false;
    for ch in input.chars() {
        if ch.is_ascii_whitespace() {
            if !out.is_empty() {
                in_space = true;
            }
        } else {
            if in_space {
                out.push(' ');
                in_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// Deterministic canonical JSON representation (sorted map keys, compact separators) for field hashing.
fn canonical_json_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut parts = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(v) = map.get(k) {
                    let key_json = serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""));
                    parts.push(format!("{key_json}:{}", canonical_json_string(v)));
                }
            }
            format!("{{{}}}", parts.join(","))
        }
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json_string).collect();
            format!("[{}]", parts.join(","))
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => {
            serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned())
        }
    }
}

fn strip_trailing_block_marker<'a>(raw_block: &'a str, clean_id: &str) -> &'a str {
    let trimmed = raw_block.trim_end();
    let marker = format!("^{clean_id}");
    let Some(prefix) = trimmed.strip_suffix(&marker) else {
        return trimmed;
    };
    if !(prefix.is_empty()
        || prefix
            .bytes()
            .last()
            .is_some_and(|b| b.is_ascii_whitespace()))
    {
        return trimmed;
    }
    let last_line_start = prefix.rfind('\n').map_or(0, |pos| pos + 1);
    let last_line = &prefix[last_line_start..];
    if last_line.contains('>')
        && last_line
            .bytes()
            .all(|b| matches!(b, b'>' | b' ' | b'\t' | b'\r'))
    {
        return prefix[..last_line_start].trim_end();
    }
    prefix.trim_end()
}

/// Computes `value_hash` for an anchor target inside `doc` (ADR-0001 §4).
pub fn compute_target_hash(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    quote: Option<&str>,
) -> Result<String, FesError> {
    match target {
        MetaAnchorTarget::Entry => Ok(compute_blake3_hex(doc.raw.as_bytes())),
        MetaAnchorTarget::Field(name) => {
            let Some(val) = doc.fields.get(name) else {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("cannot anchor to missing frontmatter field '{name}'"),
                ));
            };
            let canonical = canonical_json_string(val);
            Ok(compute_blake3_hex(canonical.as_bytes()))
        }
        MetaAnchorTarget::Block(id) => {
            let clean_id = id.trim_start_matches('^');
            let blk = doc.find_unique_block(clean_id)?;
            let raw_block = &doc.raw[blk.byte_start..blk.byte_end];
            let without_marker = strip_trailing_block_marker(raw_block, clean_id);
            let normalized = collapse_ascii_whitespace(without_marker);
            Ok(compute_blake3_hex(normalized.as_bytes()))
        }
        MetaAnchorTarget::Heading(slug) => {
            let target_slug = fes2_model::EntryId::slugify(slug);
            let Some(h) = doc
                .headings
                .iter()
                .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(slug))
            else {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("cannot anchor to missing heading '{slug}'"),
                ));
            };
            let subtree = &doc.raw[h.heading_byte_start..h.subtree_byte_end];
            let normalized = collapse_ascii_whitespace(subtree);
            Ok(compute_blake3_hex(normalized.as_bytes()))
        }
        MetaAnchorTarget::Quote => {
            let Some(q) = quote
                .map(collapse_ascii_whitespace)
                .filter(|s| !s.is_empty())
            else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "target 'quote' requires a non-empty --quote string",
                ));
            };
            let norm_body = collapse_ascii_whitespace(doc.body_str());
            if !norm_body.contains(&q) {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("quoted text not found in entry body: '{q}'"),
                ));
            }
            Ok(compute_blake3_hex(q.as_bytes()))
        }
    }
}

/// Evaluates whether a `MetaRecord` verification is still `Fresh` or `Stale` against current `doc`.
pub fn evaluate_verification(doc: &ParsedEntry, record: &MetaRecord) -> Option<VerificationStatus> {
    if record.kind != MetaKind::Verification {
        return None;
    }
    let Some(recorded_hash) = &record.value_hash else {
        return None;
    };
    let Ok(target) = MetaAnchorTarget::parse(&record.target) else {
        return Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: None,
            reason: format!("malformed anchor target '{}'", record.target),
        });
    };
    match compute_target_hash(doc, &target, record.quote.as_deref()) {
        Ok(current_hash) if &current_hash == recorded_hash => Some(VerificationStatus::Fresh),
        Ok(current_hash) => Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: Some(current_hash),
            reason: format!("content at '{}' changed since verification", record.target),
        }),
        Err(err) => Some(VerificationStatus::Stale {
            recorded_hash: recorded_hash.clone(),
            current_hash: None,
            reason: err.message,
        }),
    }
}

/// Evaluates whether a `MetaRecord` verification is still `Fresh` or `Stale` against current `doc`
/// and any superseded derived `layer_hash`es recorded in `.kb/artifacts/manifest.jsonl`.
pub fn evaluate_verification_with_superseded_layers(
    doc: &ParsedEntry,
    record: &MetaRecord,
    superseded_layers: Option<&SupersededLayerIndex>,
) -> Option<VerificationStatus> {
    let status = evaluate_verification(doc, record)?;
    if !matches!(status, VerificationStatus::Fresh) {
        return Some(status);
    }
    let Some(idx) = superseded_layers.filter(|m| !m.is_empty()) else {
        return Some(status);
    };
    let layer_hash = record
        .data
        .get("layer_hash")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(layer_raw) = layer_hash else {
        return Some(status);
    };
    let source_hash = record
        .data
        .get("source_hash")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(newer_layer) = idx.replacement_for(source_hash, layer_raw) {
        return Some(VerificationStatus::Stale {
            recorded_hash: layer_raw.to_owned(),
            current_hash: Some(newer_layer.to_owned()),
            reason: format!(
                "anchored artifact layer_hash '{layer_raw}' was superseded by '{newer_layer}'"
            ),
        });
    }
    Some(status)
}

pub fn encode_meta_jsonl_line(record: &MetaRecord) -> Result<String, FesError> {
    let mut json = serde_json::to_string(record).map_err(|err| {
        FesError::new(
            ErrorCode::IoError,
            format!("failed to serialize meta record: {err}"),
        )
    })?;
    json.push('\n');
    Ok(json)
}

pub fn parse_meta_jsonl(raw: &str) -> Result<Vec<MetaRecord>, FesError> {
    let mut out = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: MetaRecord = serde_json::from_str(trimmed).map_err(|err| {
            FesError::new(
                ErrorCode::ValidationFailed,
                format!("corrupt .kb/meta JSONL at line {}: {err}", idx + 1),
            )
        })?;
        out.push(rec);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{canonical_json_string, collapse_ascii_whitespace, parse_meta_jsonl};
    use serde_json::json;

    #[test]
    fn collapses_ascii_whitespace_and_canonicalizes_json_keys() {
        assert_eq!(collapse_ascii_whitespace("  a \n\t b\r\n c  "), "a b c");
        let a = json!({"b": 1, "a": {"y": true, "x": "hi"}});
        let b = json!({"a": {"x": "hi", "y": true}, "b": 1});
        assert_eq!(canonical_json_string(&a), canonical_json_string(&b));
    }

    #[test]
    fn rejects_corrupt_meta_jsonl_with_line_number() {
        let err = parse_meta_jsonl("{\"not\": \"a meta record\"}\n").unwrap_err();
        assert!(err.message.contains("line 1"));
    }
}
