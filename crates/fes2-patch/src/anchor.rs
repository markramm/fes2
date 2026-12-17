use crate::document::ParsedEntry;
use crate::patcher::render_unified_diff;
use fes2_model::{
    ErrorCode, FesError, MetaAnchorTarget, MetaKind, MetaRecord, StaleAnchorDiff,
    SupersededLayerIndex, VerificationStatus,
};

/// Maximum UTF-8 byte length stored in `MetaRecord::anchored_excerpt`.
pub const MAX_ANCHORED_EXCERPT_BYTES: usize = 8192;

/// Truncates `raw` to at most `max_bytes` on a UTF-8 char boundary, returning `(text, truncated)`.
pub fn truncate_anchored_excerpt(raw: &str, max_bytes: usize) -> (String, bool) {
    if raw.len() <= max_bytes {
        return (raw.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    (raw[..end].to_owned(), true)
}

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

/// Extracts the bounded anchored text snapshot for `target` inside `doc`.
pub fn extract_target_excerpt(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    quote: Option<&str>,
) -> Result<(String, bool), FesError> {
    match target {
        MetaAnchorTarget::Entry => Ok(truncate_anchored_excerpt(
            &doc.raw,
            MAX_ANCHORED_EXCERPT_BYTES,
        )),
        MetaAnchorTarget::Field(name) => {
            let Some(val) = doc.fields.get(name) else {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("cannot anchor to missing frontmatter field '{name}'"),
                ));
            };
            let text = if let Some(span) = doc.key_spans.iter().find(|s| s.key == *name) {
                doc.raw[span.key_line_start..span.value_end]
                    .trim_end()
                    .to_owned()
            } else {
                format!("{name}: {}", canonical_json_string(val))
            };
            Ok(truncate_anchored_excerpt(&text, MAX_ANCHORED_EXCERPT_BYTES))
        }
        MetaAnchorTarget::Block(id) => {
            let clean_id = id.trim_start_matches('^');
            let blk = doc.find_unique_block(clean_id)?;
            let raw_block = &doc.raw[blk.byte_start..blk.byte_end];
            let without_marker = strip_trailing_block_marker(raw_block, clean_id);
            Ok(truncate_anchored_excerpt(
                without_marker,
                MAX_ANCHORED_EXCERPT_BYTES,
            ))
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
            let subtree = doc.raw[h.heading_byte_start..h.subtree_byte_end].trim_end();
            Ok(truncate_anchored_excerpt(
                subtree,
                MAX_ANCHORED_EXCERPT_BYTES,
            ))
        }
        MetaAnchorTarget::Quote => {
            let Some(q_norm) = quote
                .map(collapse_ascii_whitespace)
                .filter(|s| !s.is_empty())
            else {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "target 'quote' requires a non-empty --quote string",
                ));
            };
            let norm_body = collapse_ascii_whitespace(doc.body_str());
            if !norm_body.contains(&q_norm) {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("quoted text not found in entry body: '{q_norm}'"),
                ));
            }
            let raw_q = quote
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&q_norm);
            Ok(truncate_anchored_excerpt(raw_q, MAX_ANCHORED_EXCERPT_BYTES))
        }
    }
}

/// Computes structured prior-vs-current diff ONLY when `status` is `VerificationStatus::Stale`.
pub fn compute_stale_anchor_diff(
    doc: &ParsedEntry,
    record: &MetaRecord,
    status: &VerificationStatus,
) -> Option<StaleAnchorDiff> {
    let VerificationStatus::Stale {
        recorded_hash,
        current_hash,
        reason: status_reason,
    } = status
    else {
        return None;
    };
    let parsed_target = MetaAnchorTarget::parse(&record.target).ok();
    let current_excerpt = parsed_target
        .as_ref()
        .and_then(|t| extract_target_excerpt(doc, t, record.quote.as_deref()).ok())
        .map(|(text, _)| text);
    let prior_excerpt = record.anchored_excerpt.clone().or_else(|| {
        (record.target == "quote")
            .then(|| record.quote.clone())
            .flatten()
    });

    let is_layer_superseded = status_reason.starts_with("anchored artifact layer_hash ")
        && parsed_target
            .as_ref()
            .and_then(|t| compute_target_hash(doc, t, record.quote.as_deref()).ok())
            .as_deref()
            == record.value_hash.as_deref();
    if is_layer_superseded {
        return Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt,
            current_excerpt,
            unified_diff: None,
            reason: "layer_superseded".to_owned(),
        });
    }

    if current_hash.is_none() {
        let reason = if status_reason.starts_with("ambiguous duplicate block id") {
            "ambiguous_anchor"
        } else {
            "anchor_removed"
        };
        return Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: None,
            prior_excerpt,
            current_excerpt: None,
            unified_diff: None,
            reason: reason.to_owned(),
        });
    }

    match (prior_excerpt, current_excerpt) {
        (Some(prior), Some(current)) => {
            let unified_diff = build_excerpt_unified_diff(&record.target, &prior, &current);
            let reason = if unified_diff.is_none() && prior == current {
                "modified_beyond_excerpt"
            } else {
                "content_modified"
            };
            Some(StaleAnchorDiff {
                target: record.target.clone(),
                prior_hash: recorded_hash.clone(),
                current_hash: current_hash.clone(),
                unified_diff,
                prior_excerpt: Some(prior),
                current_excerpt: Some(current),
                reason: reason.to_owned(),
            })
        }
        (None, current) => Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt: None,
            current_excerpt: current,
            unified_diff: None,
            reason: "prior_excerpt_unavailable".to_owned(),
        }),
        (prior, None) => Some(StaleAnchorDiff {
            target: record.target.clone(),
            prior_hash: recorded_hash.clone(),
            current_hash: current_hash.clone(),
            prior_excerpt: prior,
            current_excerpt: None,
            unified_diff: None,
            reason: "anchor_removed".to_owned(),
        }),
    }
}

fn build_excerpt_unified_diff(target: &str, prior: &str, current: &str) -> Option<String> {
    let mut old_buf = prior.to_owned();
    if !old_buf.ends_with('\n') {
        old_buf.push('\n');
    }
    let mut new_buf = current.to_owned();
    if !new_buf.ends_with('\n') {
        new_buf.push('\n');
    }
    let diff = render_unified_diff(target, &old_buf, &new_buf);
    (!diff.is_empty()).then_some(diff)
}

fn evaluate_sha256_field_verification(
    doc: &ParsedEntry,
    field: &str,
    record: &MetaRecord,
    recorded_hash: &str,
) -> VerificationStatus {
    let Some(val) = doc.fields.get(field) else {
        return VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: None,
            reason: format!("frontmatter field '{field}' removed since verification"),
        };
    };
    let item_key = if field.eq_ignore_ascii_case("sources") {
        record
            .source_ref
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    } else {
        record
            .data
            .get("item_id")
            .and_then(fes2_model::value_as_key_str)
    };
    let current = if let (Some(key), Some(items)) = (item_key.as_deref(), val.as_array()) {
        match items
            .iter()
            .find(|it| fes2_model::extract_list_item_key(field, it).as_deref() == Some(key))
        {
            Some(matched) => fes2_model::compute_item_value_hash(field, matched),
            None => {
                return VerificationStatus::Stale {
                    recorded_hash: recorded_hash.to_owned(),
                    current_hash: None,
                    reason: format!("item '{key}' removed from '{field}' since verification"),
                };
            }
        }
    } else {
        fes2_model::jcs_sha256_value_hash(val)
    };
    match current {
        Ok(cur) if cur == recorded_hash => VerificationStatus::Fresh,
        Ok(cur) => VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: Some(cur),
            reason: format!("content at 'field:{field}' changed since verification"),
        },
        Err(err) => VerificationStatus::Stale {
            recorded_hash: recorded_hash.to_owned(),
            current_hash: None,
            reason: err.message,
        },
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
    if recorded_hash.starts_with("sha256:") {
        if let MetaAnchorTarget::Field(name) = &target {
            return Some(evaluate_sha256_field_verification(
                doc,
                name,
                record,
                recorded_hash,
            ));
        }
    }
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

    #[test]
    fn truncate_anchored_excerpt_respects_utf8_char_boundaries() {
        let s = "abc🦀def";
        let (cut, truncated) = super::truncate_anchored_excerpt(s, 5);
        assert!(truncated);
        assert_eq!(cut, "abc");
        let (full, not_trunc) = super::truncate_anchored_excerpt(s, 32);
        assert!(!not_trunc);
        assert_eq!(full, s);
    }

    #[test]
    fn stale_diff_handles_legacy_record_without_prior_excerpt_and_superseded_layer() {
        let doc =
            crate::parse_entry("---\nid: e1\ntitle: Test\ntype: claim\n---\nNew body.\n").unwrap();
        let mut legacy = fes2_model::MetaRecord::simple(
            "m-old".into(),
            chrono::Utc::now(),
            "auditor".into(),
            fes2_model::MetaKind::Verification,
            "verified".into(),
        );
        legacy.value_hash = Some("blake3:old".into());
        let st = fes2_model::VerificationStatus::Stale {
            recorded_hash: "blake3:old".into(),
            current_hash: Some("blake3:new".into()),
            reason: "content at 'entry' changed since verification".into(),
        };
        let diff = super::compute_stale_anchor_diff(&doc, &legacy, &st).unwrap();
        assert_eq!(diff.reason, "prior_excerpt_unavailable");
        assert_eq!(diff.prior_excerpt, None);
        assert!(diff.current_excerpt.is_some());
        assert_eq!(diff.unified_diff, None);

        let mut layer_rec = fes2_model::MetaRecord::simple(
            "m-layer".into(),
            chrono::Utc::now(),
            "auditor".into(),
            fes2_model::MetaKind::Verification,
            "verified".into(),
        );
        layer_rec.value_hash = Some(super::compute_blake3_hex(doc.raw.as_bytes()));
        let layer_st = fes2_model::VerificationStatus::Stale {
            recorded_hash: "sha256:oldlayer".into(),
            current_hash: Some("sha256:newlayer".into()),
            reason:
                "anchored artifact layer_hash 'sha256:oldlayer' was superseded by 'sha256:newlayer'"
                    .into(),
        };
        let ldiff = super::compute_stale_anchor_diff(&doc, &layer_rec, &layer_st).unwrap();
        assert_eq!(ldiff.reason, "layer_superseded");
        assert_eq!(ldiff.prior_hash, "sha256:oldlayer");
        assert_eq!(ldiff.current_hash.as_deref(), Some("sha256:newlayer"));
        assert_eq!(ldiff.unified_diff, None);
    }
}
