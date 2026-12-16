use crate::document::{parse_entry, ParsedEntry};
use crate::yaml_emit::format_yaml_top_level_field;
use fes2_model::{EntryId, ErrorCode, FesError, PatchOp};
use similar::TextDiff;

#[derive(Debug, Clone)]
pub struct PatchedDocument {
    pub content: String,
    pub changed: bool,
    pub parsed: ParsedEntry,
}

pub fn render_unified_diff(path_label: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path_label}"), &format!("b/{path_label}"))
        .to_string()
}

/// Surgically applies `PatchOp`s in order, preserving untouched bytes, comments, and line endings.
pub fn apply_patch_ops(raw: &str, ops: &[PatchOp]) -> Result<PatchedDocument, FesError> {
    let initial = parse_entry(raw)?;
    let mut current = raw.to_owned();
    let mut any_changed = false;

    for op in ops {
        let next = apply_single_op(&current, op)?;
        if next != current {
            current = next;
            any_changed = true;
        }
    }

    if !any_changed {
        return Ok(PatchedDocument {
            content: raw.to_owned(),
            changed: false,
            parsed: initial,
        });
    }

    let reparsed = parse_entry(&current)?;
    Ok(PatchedDocument {
        content: current,
        changed: true,
        parsed: reparsed,
    })
}

fn apply_single_op(raw: &str, op: &PatchOp) -> Result<String, FesError> {
    let doc = parse_entry(raw)?;
    match op {
        PatchOp::Set { field, value } => apply_set(&doc, field, value),
        PatchOp::Append { field, value } => apply_append(&doc, field, value),
        PatchOp::Remove { field, value } => apply_remove(&doc, field, value),
        PatchOp::Unset { field } => apply_unset(&doc, field),
        PatchOp::ReplaceSection { heading, content } => {
            apply_replace_section(&doc, heading, content)
        }
        PatchOp::AppendSection { heading, content } => apply_append_section(&doc, heading, content),
        PatchOp::ReplaceBlock { block_id, content } => apply_replace_block(&doc, block_id, content),
    }
}

fn apply_set(
    doc: &ParsedEntry,
    field: &str,
    value: &serde_json::Value,
) -> Result<String, FesError> {
    if doc.fields.get(field) == Some(value) {
        return Ok(doc.raw.clone());
    }
    let nl = doc.newline;
    if let Some(span) = doc.key_spans.iter().find(|s| s.key == field) {
        let comment = if matches!(
            value,
            serde_json::Value::Array(_) | serde_json::Value::Object(_)
        ) {
            None
        } else {
            span.inline_comment.as_deref()
        };
        let rendered = format_yaml_top_level_field(field, value, nl, comment);
        let mut out = String::with_capacity(doc.raw.len() + rendered.len());
        out.push_str(&doc.raw[..span.key_line_start]);
        out.push_str(&rendered);
        out.push_str(&doc.raw[span.value_end..]);
        Ok(out)
    } else {
        let rendered = format_yaml_top_level_field(field, value, nl, None);
        let insert_at = doc
            .key_spans
            .last()
            .map_or(doc.fm_content_end, |s| s.value_end);
        let mut out = String::with_capacity(doc.raw.len() + rendered.len());
        out.push_str(&doc.raw[..insert_at]);
        out.push_str(&rendered);
        out.push_str(&doc.raw[insert_at..]);
        Ok(out)
    }
}

fn apply_append(
    doc: &ParsedEntry,
    field: &str,
    value: &serde_json::Value,
) -> Result<String, FesError> {
    let mut items = match doc.fields.get(field) {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(serde_json::Value::Array(existing)) => existing.clone(),
        Some(_) => {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("cannot append to non-list field '{field}'"),
            ));
        }
    };
    if items.contains(value) {
        return Ok(doc.raw.clone());
    }
    items.push(value.clone());
    apply_set(doc, field, &serde_json::Value::Array(items))
}

fn apply_remove(
    doc: &ParsedEntry,
    field: &str,
    value: &serde_json::Value,
) -> Result<String, FesError> {
    let Some(existing_val) = doc.fields.get(field) else {
        return Ok(doc.raw.clone());
    };
    let serde_json::Value::Array(items) = existing_val else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("cannot remove item from non-list field '{field}'"),
        ));
    };
    if !items.contains(value) {
        return Ok(doc.raw.clone());
    }
    let filtered: Vec<serde_json::Value> = items.iter().filter(|&v| v != value).cloned().collect();
    if filtered.is_empty() {
        apply_unset(doc, field)
    } else {
        apply_set(doc, field, &serde_json::Value::Array(filtered))
    }
}

fn apply_unset(doc: &ParsedEntry, field: &str) -> Result<String, FesError> {
    if matches!(field, "id" | "title" | "type") {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            format!("cannot unset universal required field '{field}'"),
        ));
    }
    let Some(span) = doc.key_spans.iter().find(|s| s.key == field) else {
        return Ok(doc.raw.clone());
    };
    let mut out = String::with_capacity(doc.raw.len());
    out.push_str(&doc.raw[..span.key_line_start]);
    out.push_str(&doc.raw[span.value_end..]);
    Ok(out)
}

fn apply_replace_section(
    doc: &ParsedEntry,
    heading_query: &str,
    content: &str,
) -> Result<String, FesError> {
    let target_slug = EntryId::slugify(heading_query);
    let Some(h) = doc
        .headings
        .iter()
        .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(heading_query))
    else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("heading '{heading_query}' not found in entry"),
        ));
    };
    let nl = doc.newline;
    let clean = content.trim_matches(['\n', '\r']);
    let replacement = if clean.is_empty() {
        nl.to_owned()
    } else {
        format!("{nl}{clean}{nl}{nl}")
    };
    let mut out = String::with_capacity(doc.raw.len() + replacement.len());
    out.push_str(&doc.raw[..h.content_byte_start]);
    out.push_str(&replacement);
    out.push_str(&doc.raw[h.subtree_byte_end..]);
    Ok(out)
}

fn apply_append_section(
    doc: &ParsedEntry,
    heading_query: &str,
    content: &str,
) -> Result<String, FesError> {
    let target_slug = EntryId::slugify(heading_query);
    let nl = doc.newline;
    let clean = content.trim_matches(['\n', '\r']);
    if let Some(h) = doc
        .headings
        .iter()
        .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(heading_query))
    {
        let existing = doc.raw[h.content_byte_start..h.subtree_byte_end].trim_end();
        let mut out = String::with_capacity(doc.raw.len() + clean.len() + 8);
        out.push_str(&doc.raw[..h.content_byte_start]);
        if existing.is_empty() {
            out.push_str(&format!("{nl}{clean}{nl}{nl}"));
        } else {
            out.push_str(&format!("{existing}{nl}{clean}{nl}{nl}"));
        }
        out.push_str(&doc.raw[h.subtree_byte_end..]);
        Ok(out)
    } else {
        let mut out = doc.raw.trim_end().to_owned();
        out.push_str(&format!("{nl}{nl}## {heading_query}{nl}{nl}{clean}{nl}"));
        Ok(out)
    }
}

fn apply_replace_block(
    doc: &ParsedEntry,
    block_id: &str,
    content: &str,
) -> Result<String, FesError> {
    let clean_id = block_id.trim_start_matches('^');
    let Some(blk) = doc.blocks.iter().find(|b| b.id == clean_id) else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("block '^{clean_id}' not found in entry"),
        ));
    };
    let nl = doc.newline;
    let clean_text = content.trim_end_matches(['\n', '\r']);
    let with_marker = if clean_text.ends_with(&format!(" ^{clean_id}")) {
        format!("{clean_text}{nl}")
    } else {
        format!("{clean_text} ^{clean_id}{nl}")
    };
    let mut out = String::with_capacity(doc.raw.len() + with_marker.len());
    out.push_str(&doc.raw[..blk.byte_start]);
    out.push_str(&with_marker);
    out.push_str(&doc.raw[blk.byte_end..]);
    Ok(out)
}
