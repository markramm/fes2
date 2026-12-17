use crate::document::{parse_entry, split_lines_with_offsets, ParsedEntry};
use crate::frontmatter_scan::{is_block_scalar_header, split_top_level_key_colon};
use crate::markdown_scan::{
    find_trailing_thematic_break_offset, is_closing_fence_line, scan_body_wikilink_spans,
};
use crate::yaml_emit::{format_yaml_inline_value, format_yaml_top_level_field};
use fes2_model::{EntryId, ErrorCode, FesError, PatchOp};
use similar::TextDiff;
use std::collections::{BTreeMap, BTreeSet};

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
    verify_untouched_frontmatter_keys(&initial.fields, &reparsed.fields, ops)?;
    Ok(PatchedDocument {
        content: current,
        changed: true,
        parsed: reparsed,
    })
}

/// Post-patch semantic oracle: asserts that every frontmatter key NOT targeted by `ops`
/// exists with the exact same parsed semantic value before and after patching, and that no
/// unexpected keys appeared.
pub fn verify_untouched_frontmatter_keys(
    before: &BTreeMap<String, serde_json::Value>,
    after: &BTreeMap<String, serde_json::Value>,
    ops: &[PatchOp],
) -> Result<(), FesError> {
    let mut touched = BTreeSet::new();
    for op in ops {
        match op {
            PatchOp::Set { field, .. }
            | PatchOp::Append { field, .. }
            | PatchOp::Remove { field, .. }
            | PatchOp::Unset { field } => {
                touched.insert(field.as_str());
            }
            PatchOp::ReplaceSection { .. }
            | PatchOp::AppendSection { .. }
            | PatchOp::ReplaceBlock { .. }
            | PatchOp::ReplaceBody { .. } => {}
        }
    }

    for (key, before_val) in before {
        if touched.contains(key.as_str()) {
            continue;
        }
        match after.get(key) {
            None => {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "post-patch semantic invariant violated: untouched frontmatter key '{key}' disappeared"
                    ),
                ));
            }
            Some(after_val) if after_val != before_val => {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    format!(
                        "post-patch semantic invariant violated: untouched frontmatter key '{key}' changed value"
                    ),
                ));
            }
            Some(_) => {}
        }
    }

    for key in after.keys() {
        if !touched.contains(key.as_str()) && !before.contains_key(key) {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "post-patch semantic invariant violated: unexpected frontmatter key '{key}' appeared"
                ),
            ));
        }
    }
    Ok(())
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
        PatchOp::ReplaceBody { content } => apply_replace_body(&doc, content),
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

fn detect_block_list_indent(span_text: &str) -> Option<String> {
    if !span_text.ends_with('\n') {
        return None;
    }
    let mut lines = span_text.lines();
    let header = lines.next()?;
    let (_, after_colon) = split_top_level_key_colon(header)?;
    let after_trimmed = after_colon.trim_start();
    if !after_trimmed.is_empty() && !after_trimmed.starts_with('#') {
        return None;
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent_len = line.bytes().take_while(|&b| b == b' ').count();
        let after_indent = &line[indent_len..];
        if after_indent.starts_with("- ") || after_indent == "-" {
            return Some(line[..indent_len].to_owned());
        }
        return None;
    }
    None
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
    if !items.is_empty() {
        if let Some(span) = doc.key_spans.iter().find(|s| s.key == field) {
            let span_text = &doc.raw[span.key_line_start..span.value_end];
            if let Some(indent) = detect_block_list_indent(span_text) {
                let nl = doc.newline;
                let rendered = format_yaml_inline_value(value);
                let insert = format!("{indent}- {rendered}{nl}");
                let mut out = String::with_capacity(doc.raw.len() + insert.len());
                out.push_str(&doc.raw[..span.value_end]);
                out.push_str(&insert);
                out.push_str(&doc.raw[span.value_end..]);
                return Ok(out);
            }
        }
    }
    items.push(value.clone());
    apply_set(doc, field, &serde_json::Value::Array(items))
}

fn try_remove_from_block_list(
    doc: &ParsedEntry,
    field: &str,
    value: &serde_json::Value,
    expected_remaining: usize,
) -> Option<String> {
    let span = doc.key_spans.iter().find(|s| s.key == field)?;
    let span_text = &doc.raw[span.key_line_start..span.value_end];
    let indent = detect_block_list_indent(span_text)?;
    let item_prefix = format!("{indent}- ");
    let lines = split_lines_with_offsets(span_text);
    let mut deletions: Vec<(usize, usize)> = Vec::new();
    let mut surviving = 0usize;

    for line in lines.iter().skip(1) {
        let trimmed = line.text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let item_rhs = line.text.strip_prefix(&item_prefix)?;
        if is_block_scalar_header(item_rhs) {
            return None;
        }
        let yaml_item: serde_yaml::Value = serde_yaml::from_str(item_rhs).ok()?;
        let json_item = serde_json::to_value(yaml_item).ok()?;
        if json_item == *value {
            deletions.push((
                span.key_line_start + line.byte_start,
                span.key_line_start + line.byte_end,
            ));
        } else {
            surviving += 1;
        }
    }

    if deletions.is_empty() || surviving != expected_remaining {
        return None;
    }

    let mut out = String::with_capacity(doc.raw.len());
    let mut cursor = 0usize;
    for (start, end) in deletions {
        out.push_str(&doc.raw[cursor..start]);
        cursor = end;
    }
    out.push_str(&doc.raw[cursor..]);
    Some(out)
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
    let exact_match = items.contains(value);
    let Some(filtered) = fes2_model::filter_list_items_for_remove(field, items, value) else {
        return Ok(doc.raw.clone());
    };
    if filtered.is_empty() {
        apply_unset(doc, field)
    } else if exact_match {
        if let Some(surgical) = try_remove_from_block_list(doc, field, value, filtered.len()) {
            Ok(surgical)
        } else {
            apply_set(doc, field, &serde_json::Value::Array(filtered))
        }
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
    let clean = normalize_newlines(content.trim_matches(['\n', '\r']), nl);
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
    let clean = normalize_newlines(content.trim_matches(['\n', '\r']), nl);
    if let Some(h) = doc
        .headings
        .iter()
        .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(heading_query))
    {
        let section_raw = &doc.raw[h.content_byte_start..h.subtree_byte_end];
        let mut out = String::with_capacity(doc.raw.len() + clean.len() + 12);
        out.push_str(&doc.raw[..h.content_byte_start]);
        if let Some(hr_offset) = find_trailing_thematic_break_offset(section_raw) {
            let before_trimmed = section_raw[..hr_offset].trim_end();
            let hr_tail = &section_raw[hr_offset..];
            if before_trimmed.is_empty() {
                out.push_str(&format!("{nl}{clean}{nl}{nl}"));
            } else {
                out.push_str(&format!("{before_trimmed}{nl}{clean}{nl}{nl}"));
            }
            out.push_str(hr_tail);
            if !hr_tail.ends_with('\n') {
                out.push_str(nl);
            }
        } else {
            let existing = section_raw.trim_end();
            if existing.is_empty() {
                out.push_str(&format!("{nl}{clean}{nl}{nl}"));
            } else {
                out.push_str(&format!("{existing}{nl}{clean}{nl}{nl}"));
            }
        }
        out.push_str(&doc.raw[h.subtree_byte_end..]);
        Ok(out)
    } else {
        let mut out = doc.raw.trim_end().to_owned();
        out.push_str(&format!("{nl}{nl}## {heading_query}{nl}{nl}{clean}{nl}"));
        Ok(out)
    }
}

fn normalize_newlines(text: &str, nl: &str) -> String {
    let lf_only = text.replace("\r\n", "\n").replace('\r', "\n");
    if nl == "\r\n" {
        lf_only.replace('\n', "\r\n")
    } else {
        lf_only
    }
}

fn ends_with_block_marker(text: &str, clean_id: &str) -> bool {
    let trimmed = text.trim_end_matches([' ', '\t']);
    let marker = format!("^{clean_id}");
    trimmed.strip_suffix(&marker).is_some_and(|prefix| {
        prefix.is_empty()
            || prefix
                .bytes()
                .last()
                .is_some_and(|b| b.is_ascii_whitespace())
    })
}

fn standalone_marker_prefix(raw_block: &str, clean_id: &str) -> Option<String> {
    let marker = format!("^{clean_id}");
    let mut lines = raw_block.lines();
    let first = lines.next()?;
    let mut last = first;
    let mut count = 1usize;
    for l in lines {
        last = l;
        count += 1;
    }
    if count <= 1 {
        return None;
    }
    if last.trim() == marker {
        return Some(String::new());
    }
    let before = last.trim_end().strip_suffix(&marker)?;
    if !before.is_empty()
        && before.contains('>')
        && before.bytes().all(|b| matches!(b, b'>' | b' ' | b'\t'))
    {
        return Some(before.to_owned());
    }
    None
}

fn last_line_is_fence_delimiter(text: &str) -> bool {
    text.lines().last().is_some_and(is_closing_fence_line)
}

fn apply_replace_block(
    doc: &ParsedEntry,
    block_id: &str,
    content: &str,
) -> Result<String, FesError> {
    let clean_id = block_id.trim_start_matches('^');
    let blk = doc.find_unique_block(clean_id)?;
    let nl = doc.newline;
    let clean_text = normalize_newlines(content.trim_end_matches(['\n', '\r']), nl);
    let raw_block = &doc.raw[blk.byte_start..blk.byte_end];
    let with_marker = if ends_with_block_marker(&clean_text, clean_id) {
        format!("{clean_text}{nl}")
    } else if clean_text.trim().is_empty() {
        format!("^{clean_id}{nl}")
    } else if last_line_is_fence_delimiter(&clean_text) {
        format!("{clean_text}{nl}^{clean_id}{nl}")
    } else if let Some(prefix) = standalone_marker_prefix(raw_block, clean_id) {
        let last_is_quote = clean_text
            .lines()
            .last()
            .is_some_and(|l| l.trim_start().starts_with('>'));
        if !prefix.is_empty() && last_is_quote {
            format!("{clean_text}{nl}{prefix}^{clean_id}{nl}")
        } else {
            format!("{clean_text}{nl}^{clean_id}{nl}")
        }
    } else {
        format!("{clean_text} ^{clean_id}{nl}")
    };
    let mut out = String::with_capacity(doc.raw.len() + with_marker.len());
    out.push_str(&doc.raw[..blk.byte_start]);
    out.push_str(&with_marker);
    out.push_str(&doc.raw[blk.byte_end..]);
    Ok(out)
}

fn apply_replace_body(doc: &ParsedEntry, content: &str) -> Result<String, FesError> {
    let fm_prefix = &doc.raw[..doc.body_byte_start];
    let needs_sep = !fm_prefix.ends_with('\n') && !content.is_empty();
    let extra = if needs_sep { doc.newline.len() } else { 0 };
    let mut out = String::with_capacity(fm_prefix.len() + extra + content.len());
    out.push_str(fm_prefix);
    if needs_sep {
        out.push_str(doc.newline);
    }
    out.push_str(content);
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WikilinkResolution {
    KeepInScope,
    Qualify {
        target_kb: String,
        target_id: String,
    },
    Ambiguous,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikilinkRewrite {
    pub line: usize,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewrittenWikilinks {
    pub content: String,
    pub changed: bool,
    pub rewrites: Vec<WikilinkRewrite>,
    pub ambiguous_skipped: usize,
    pub missing_skipped: usize,
}

/// Byte-preservingly qualifies bare `[[slug]]` wikilinks in prose while leaving
/// already-qualified links, code fences/spans, frontmatter, and aliases/anchors intact.
pub fn qualify_bare_wikilinks(
    raw: &str,
    mut resolve: impl FnMut(&str) -> WikilinkResolution,
) -> RewrittenWikilinks {
    let spans = scan_body_wikilink_spans(raw);
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut rewrites = Vec::new();
    let mut ambiguous_skipped = 0usize;
    let mut missing_skipped = 0usize;

    for span in spans {
        if span.kb.is_some() {
            continue;
        }
        match resolve(&span.raw_target) {
            WikilinkResolution::KeepInScope => {}
            WikilinkResolution::Ambiguous => ambiguous_skipped += 1,
            WikilinkResolution::Missing => missing_skipped += 1,
            WikilinkResolution::Qualify {
                target_kb,
                target_id,
            } => {
                let replacement = format!("{target_kb}:{target_id}");
                rewrites.push(WikilinkRewrite {
                    line: span.line,
                    from: span.raw_target,
                    to: replacement.clone(),
                });
                edits.push((span.target_byte_start, span.target_byte_end, replacement));
            }
        }
    }

    if edits.is_empty() {
        return RewrittenWikilinks {
            content: raw.to_owned(),
            changed: false,
            rewrites,
            ambiguous_skipped,
            missing_skipped,
        };
    }

    let extra: usize = edits.iter().map(|(_, _, rep)| rep.len()).sum();
    let mut out = String::with_capacity(raw.len() + extra);
    let mut cursor = 0usize;
    for (start, end, rep) in edits {
        out.push_str(&raw[cursor..start]);
        out.push_str(&rep);
        cursor = end;
    }
    out.push_str(&raw[cursor..]);

    RewrittenWikilinks {
        content: out,
        changed: true,
        rewrites,
        ambiguous_skipped,
        missing_skipped,
    }
}
