//! Anchors: the hash a meta record keeps of the text it is about, and the check that the text
//! has not changed since.

use crate::document::ParsedEntry;
use fes2_model::{ErrorCode, FesError, MetaAnchorTarget, MetaRecord};

mod diff;
mod item;
mod verify;
pub use diff::compute_stale_anchor_diff;
pub use item::{recorded_position, ItemAnchor, ItemAnchors};
pub use verify::{evaluate_verification, evaluate_verification_with_superseded_layers};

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

pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    format!("sha256:{}", fes2_model::sha256::sha256_bytes_hex(bytes))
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

/// Legacy UTF-8 key-sorted JSON serializer retained ONLY for read-only verification of historical
/// `blake3:` `field:<name>` meta records written prior to RFC 8785 JCS unification.
pub(crate) fn legacy_blake3_canonical_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut parts = Vec::with_capacity(keys.len());
            for k in keys {
                if let Some(v) = map.get(k) {
                    let key_json = serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""));
                    parts.push(format!("{key_json}:{}", legacy_blake3_canonical_json(v)));
                }
            }
            format!("{{{}}}", parts.join(","))
        }
        serde_json::Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(legacy_blake3_canonical_json).collect();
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

pub(crate) fn strip_trailing_block_marker<'a>(raw_block: &'a str, clean_id: &str) -> &'a str {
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

pub(crate) fn resolve_doc_field_value<'a>(
    doc: &'a ParsedEntry,
    field: &str,
) -> Option<&'a serde_json::Value> {
    if let Some(val) = doc.fields.get(field) {
        return Some(val);
    }
    let (root, rest) = field.split_once('.')?;
    let root_val = doc.fields.get(root)?;
    let path: Vec<String> = rest.split('.').map(str::to_owned).collect();
    fes2_model::get_nested_key(root_val, &path)
}

fn extract_data_item_id(
    data: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Option<String> {
    match data.get("item_id")? {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Array(_)
        | serde_json::Value::Object(_) => None,
    }
}

fn lookup_field_in_map<'a>(
    map: &'a serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Option<&'a serde_json::Value> {
    if let Some(val) = map.get(field) {
        return Some(val);
    }
    let (root, rest) = field.split_once('.')?;
    let root_val = map.get(root)?;
    let path: Vec<String> = rest.split('.').map(str::to_owned).collect();
    fes2_model::get_nested_key(root_val, &path)
}

/// Resolves `field` under the strict YAML 1.2 rules for JCS hashing (normalizing offset datetimes
/// to UTC RFC 3339 and refusing non-finite floats, `|i| > 2^53-1`, naive datetimes, non-string
/// keys, and duplicate keys). Falls back to parsing only the target root key's YAML span if an
/// unrelated frontmatter field fails strict JCS checks.
pub fn resolve_strict_jcs_field_value(
    doc: &ParsedEntry,
    field: &str,
) -> Result<Option<serde_json::Value>, FesError> {
    let fm_slice = &doc.raw[doc.fm_content_start..doc.fm_content_end];
    if fm_slice.trim().is_empty() {
        return Ok(resolve_doc_field_value(doc, field).cloned());
    }
    match fes2_model::parse_yaml12_for_jcs(fm_slice) {
        Ok(serde_json::Value::Object(map)) => {
            if let Some(val) = lookup_field_in_map(&map, field) {
                return Ok(Some(val.clone()));
            }
            Ok(resolve_doc_field_value(doc, field).cloned())
        }
        Ok(_) => Ok(resolve_doc_field_value(doc, field).cloned()),
        Err(full_err) => {
            let root = field.split('.').next().unwrap_or(field);
            if let Some(span) = doc.key_spans.iter().find(|s| s.key == root) {
                let slice = &doc.raw[span.key_line_start..span.value_end];
                match fes2_model::parse_yaml12_for_jcs(slice) {
                    Ok(serde_json::Value::Object(map)) => {
                        return Ok(lookup_field_in_map(&map, field).cloned());
                    }
                    Ok(_) => return Ok(None),
                    Err(field_err) => return Err(FesError::from(field_err)),
                }
            }
            if resolve_doc_field_value(doc, field).is_some() {
                return Err(FesError::from(full_err));
            }
            Ok(None)
        }
    }
}

/// Extracts the exact ASCII-whitespace-normalized passage text hashed for `block:^<id>`,
/// `heading:<slug>`, or `quote` anchors. See `docs/meta-format.md` §4.3.
pub(crate) fn normalized_passage_anchor_text(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    quote: Option<&str>,
) -> Result<String, FesError> {
    match target {
        MetaAnchorTarget::Block(id) => {
            let clean_id = id.trim_start_matches('^');
            let blk = doc.find_unique_block(clean_id)?;
            let raw_block = &doc.raw[blk.byte_start..blk.byte_end];
            let without_marker = strip_trailing_block_marker(raw_block, clean_id);
            Ok(collapse_ascii_whitespace(without_marker))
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
            Ok(collapse_ascii_whitespace(subtree))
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
            Ok(q)
        }
        MetaAnchorTarget::Entry | MetaAnchorTarget::Field(_) => Err(FesError::new(
            ErrorCode::InvalidArgument,
            "not a passage anchor target",
        )),
    }
}

/// Computes `value_hash` (`sha256:`) for an anchor target inside `doc`.
/// See ADR-0001 §4, ADR-0055 §3.2, and `docs/meta-format.md` §4.
pub fn compute_target_hash(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    quote: Option<&str>,
) -> Result<String, FesError> {
    compute_target_hash_with_data(doc, target, quote, &std::collections::BTreeMap::new())
}

/// Computes `value_hash` (`sha256:`) for an anchor target inside `doc`, honoring item-scoped
/// `data.item_id` for list fields (`field:claims`, `field:sources`, etc.) and dotted paths (`field:a.b`).
pub fn compute_target_hash_with_data(
    doc: &ParsedEntry,
    target: &MetaAnchorTarget,
    quote: Option<&str>,
    data: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<String, FesError> {
    match target {
        MetaAnchorTarget::Entry => fes2_model::compute_entry_content_hash(&doc.raw),
        MetaAnchorTarget::Field(name) => {
            let Some(val) = resolve_strict_jcs_field_value(doc, name)? else {
                return Err(FesError::new(
                    ErrorCode::NotFound,
                    format!("cannot anchor to missing frontmatter field '{name}'"),
                ));
            };
            if let (Some(item_key), Some(items)) = (extract_data_item_id(data), val.as_array()) {
                return compute_keyed_item_hash(name, items, &item_key, data);
            }
            fes2_model::compute_field_value_hash(name, &val)
        }
        MetaAnchorTarget::Block(_) | MetaAnchorTarget::Heading(_) | MetaAnchorTarget::Quote => {
            let normalized = normalized_passage_anchor_text(doc, target, quote)?;
            Ok(compute_sha256_hex(normalized.as_bytes()))
        }
    }
}

/// Hashes the item of the list `field` that has the key `item_key`. When several items that differ
/// have it, `data.source_index` must pick one of them: a check of one is not a check of another.
fn compute_keyed_item_hash(
    field: &str,
    items: &[serde_json::Value],
    item_key: &str,
    data: &std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<String, FesError> {
    let hash = |i: usize| fes2_model::compute_item_value_hash(field, &items[i]);
    let with_key: Vec<usize> = (0..items.len())
        .filter(|&i| {
            fes2_model::extract_list_item_key(field, &items[i]).as_deref() == Some(item_key)
        })
        .collect();
    let Some(&first) = with_key.first() else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("cannot anchor to missing item '{item_key}' in field '{field}'"),
        ));
    };
    let index = data.get("source_index").and_then(serde_json::Value::as_u64);
    refuse_index_of_item_with_id(field, items, item_key, index)?;
    if with_key.len() == 1 {
        return hash(first);
    }
    if let Some(&picked) = with_key.iter().find(|&&i| u64::try_from(i).ok() == index) {
        return hash(picked);
    }
    let first_hash = hash(first)?;
    if with_key
        .iter()
        .all(|&i| hash(i).is_ok_and(|h| h == first_hash))
    {
        return Ok(first_hash);
    }
    let places: Vec<String> = with_key.iter().map(ToString::to_string).collect();
    let places = places.join(", ");
    Err(FesError::new(
        ErrorCode::MetaItemUnmatched,
        format!("several items in '{field}' have the key '{item_key}' and differ (at {places})"),
    )
    .with_suggestion(format!(
        "Set data.source_index to the position of the item you mean ({places}, counted from 0), or give each item its own 'id:'."
    )))
}

/// Refuses an `index` that points at a source with the URL `item_key` and an `id:` of its own. The
/// `id:` is its key, so the URL names another source and the request contradicts itself.
fn refuse_index_of_item_with_id(
    field: &str,
    items: &[serde_json::Value],
    item_key: &str,
    index: Option<u64>,
) -> Result<(), FesError> {
    let item = index
        .and_then(|i| usize::try_from(i).ok())
        .and_then(|i| items.get(i))
        .filter(|_| field.eq_ignore_ascii_case("sources"));
    let id = item
        .filter(|it| fes2_model::extract_source_ref(it).as_deref() == Some(item_key))
        .and_then(fes2_model::extract_item_id)
        .filter(|id| id != item_key);
    let Some(id) = id else {
        return Ok(());
    };
    Err(FesError::new(
        ErrorCode::MetaItemUnmatched,
        format!("data.source_index points at the item '{id}' in '{field}', which '{item_key}' does not name because it has an 'id:'"),
    )
    .with_suggestion(format!(
        "Set data.item_id to '{id}' if you mean that item, or correct data.source_index."
    )))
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
            let Some(val) = resolve_doc_field_value(doc, name) else {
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
                let fallback = fes2_model::jcs_serialize(val)
                    .unwrap_or_else(|_| legacy_blake3_canonical_json(val));
                format!("{name}: {fallback}")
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
mod tests;
