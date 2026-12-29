//! Applies patch operations to an entry's text, changing only the bytes the operations name.

mod body;
mod list;
pub(crate) mod list_split;
mod list_split_flow;
pub mod move_links;
#[cfg(test)]
mod tests;
mod wikilinks;

pub use crate::patcher::move_links::{
    link_target_names_entry, relative_markdown_path, resolve_relative_markdown_path,
    rewrite_links_for_moved_entry, LinkEdit, MoveLinkSpec, RewrittenLinks,
};

use crate::document::{
    assemble_parsed_entry_from_frontmatter, parse_frontmatter_only, parse_frontmatter_values,
    split_lines_with_offsets_at, FrontmatterKeySpan, ParsedEntry, ParsedFrontmatter,
};
use crate::markdown_scan::{scan_markdown_body, ScannedMarkdownBody};
use crate::patcher::body::{
    append_section_in_body, replace_block_in_body, replace_section_in_body, AppendSectionEdit,
};
use crate::patcher::list::{try_surgical_block_list_append, try_surgical_block_list_remove};
pub use crate::patcher::wikilinks::{
    qualify_bare_wikilinks, RewrittenWikilinks, WikilinkResolution, WikilinkRewrite,
};
use crate::yaml_emit::{format_yaml_top_level_field, is_inline_yaml_value};
use fes2_model::{ErrorCode, FesError, PatchOp};
use similar::TextDiff;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Deref;
use std::sync::OnceLock;

/// Immutable post-patch entry snapshot holding parsed frontmatter state while deferring Markdown
/// body scanning (`headings`, `blocks`, `wikilinks`, `markdown_links`, `asset_embeds`) until dereferenced.
#[derive(Debug, Clone)]
pub struct LazyParsedEntry {
    pub raw: String,
    pub has_bom: bool,
    pub newline: &'static str,
    pub fm_content_start: usize,
    pub fm_content_end: usize,
    pub body_byte_start: usize,
    pub frontmatter_lines: (usize, usize),
    pub key_spans: Vec<FrontmatterKeySpan>,
    pub fields: BTreeMap<String, serde_json::Value>,
    full_cache: OnceLock<ParsedEntry>,
}

impl LazyParsedEntry {
    pub fn frontmatter_raw_str(&self) -> &str {
        &self.raw[..self.body_byte_start]
    }

    pub fn body_str(&self) -> &str {
        &self.raw[self.body_byte_start..]
    }

    /// Returns `true` if the Markdown body has been scanned into `ParsedEntry` spans.
    pub fn is_body_scanned(&self) -> bool {
        self.full_cache.get().is_some()
    }

    /// Consumes `self` into an owned [`ParsedEntry`], scanning the body once if not yet scanned.
    pub fn into_parsed_entry(self) -> ParsedEntry {
        if let Some(cached) = self.full_cache.into_inner() {
            return cached;
        }
        assemble_parsed_entry_from_frontmatter(
            self.raw,
            ParsedFrontmatter {
                has_bom: self.has_bom,
                newline: self.newline,
                fm_content_start: self.fm_content_start,
                fm_content_end: self.fm_content_end,
                body_byte_start: self.body_byte_start,
                close_line_no: self.frontmatter_lines.1,
                key_spans: self.key_spans,
                fields: self.fields,
            },
        )
    }

    fn materialize(&self) -> ParsedEntry {
        assemble_parsed_entry_from_frontmatter(
            self.raw.clone(),
            ParsedFrontmatter {
                has_bom: self.has_bom,
                newline: self.newline,
                fm_content_start: self.fm_content_start,
                fm_content_end: self.fm_content_end,
                body_byte_start: self.body_byte_start,
                close_line_no: self.frontmatter_lines.1,
                key_spans: self.key_spans.clone(),
                fields: self.fields.clone(),
            },
        )
    }
}

impl Deref for LazyParsedEntry {
    type Target = ParsedEntry;

    fn deref(&self) -> &Self::Target {
        self.full_cache.get_or_init(|| self.materialize())
    }
}

#[derive(Debug, Clone)]
pub struct PatchedDocument {
    pub content: String,
    pub changed: bool,
    pub parsed: LazyParsedEntry,
}

pub fn render_unified_diff(path_label: &str, old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .context_radius(3)
        .header(&format!("a/{path_label}"), &format!("b/{path_label}"))
        .to_string()
}

/// Surgically applies `PatchOp`s in a single pass across the batch: parses initial frontmatter
/// once, updates frontmatter state incrementally without per-op full-document re-parses, verifies
/// emitted frontmatter once at batch completion when mutated, and scans Markdown body spans lazily
/// only when body ops are present.
pub fn apply_patch_ops(raw: &str, ops: &[PatchOp]) -> Result<PatchedDocument, FesError> {
    let parsed_fm = parse_frontmatter_only(raw)?;
    let initial_fields = parsed_fm.fields.clone();
    let mut session = PatchSession::new(raw, parsed_fm);

    for op in ops {
        session.apply_op(op)?;
    }

    session.finish(raw, &initial_fields, ops)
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

fn count_newlines(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

fn shift_usize(val: usize, sub: usize, add: usize) -> usize {
    val.saturating_sub(sub).saturating_add(add)
}

struct FrontmatterState {
    buf: String,
    has_bom: bool,
    newline: &'static str,
    content_start: usize,
    content_end: usize,
    key_spans: Vec<FrontmatterKeySpan>,
    fields: BTreeMap<String, serde_json::Value>,
    buf_mutated: bool,
    yaml_mutated: bool,
}

impl FrontmatterState {
    fn close_line_no(&self) -> usize {
        1 + count_newlines(&self.buf[..self.content_end])
    }

    fn ensure_trailing_newline(&mut self) {
        if !self.buf.ends_with('\n') {
            self.buf.push_str(self.newline);
            self.buf_mutated = true;
        }
    }

    fn replace_key_span(&mut self, idx: usize, replacement: &str, inline_comment: Option<String>) {
        let start = self.key_spans[idx].key_line_start;
        let old_end = self.key_spans[idx].value_end;
        let old_len = old_end - start;
        let new_len = replacement.len();
        let old_lines = count_newlines(&self.buf[start..old_end]);
        let new_lines = count_newlines(replacement);
        self.buf.replace_range(start..old_end, replacement);
        self.key_spans[idx].value_end = start + new_len;
        self.key_spans[idx].inline_comment = inline_comment;
        for span in self.key_spans.iter_mut().skip(idx + 1) {
            span.key_line_start = shift_usize(span.key_line_start, old_len, new_len);
            span.value_end = shift_usize(span.value_end, old_len, new_len);
            span.line_number = shift_usize(span.line_number, old_lines, new_lines);
        }
        self.content_end = shift_usize(self.content_end, old_len, new_len);
        self.buf_mutated = true;
        self.yaml_mutated = true;
    }

    fn append_to_key_span(&mut self, idx: usize, inserted: &str) {
        let insert_at = self.key_spans[idx].value_end;
        let add_len = inserted.len();
        let add_lines = count_newlines(inserted);
        self.buf.replace_range(insert_at..insert_at, inserted);
        self.key_spans[idx].value_end += add_len;
        for span in self.key_spans.iter_mut().skip(idx + 1) {
            span.key_line_start += add_len;
            span.value_end += add_len;
            span.line_number += add_lines;
        }
        self.content_end += add_len;
        self.buf_mutated = true;
        self.yaml_mutated = true;
    }

    fn insert_new_key(&mut self, key: &str, rendered: &str) {
        let insert_at = self
            .key_spans
            .last()
            .map_or(self.content_end, |s| s.value_end);
        let line_no = 1 + count_newlines(&self.buf[..insert_at]);
        let new_len = rendered.len();
        self.buf.replace_range(insert_at..insert_at, rendered);
        self.content_end += new_len;
        self.key_spans.push(FrontmatterKeySpan {
            key: key.to_owned(),
            key_line_start: insert_at,
            value_end: insert_at + new_len,
            inline_comment: None,
            line_number: line_no,
        });
        self.buf_mutated = true;
        self.yaml_mutated = true;
    }

    fn remove_key_span(&mut self, idx: usize) {
        let start = self.key_spans[idx].key_line_start;
        let old_end = self.key_spans[idx].value_end;
        let old_len = old_end - start;
        let old_lines = count_newlines(&self.buf[start..old_end]);
        self.buf.replace_range(start..old_end, "");
        self.key_spans.remove(idx);
        for span in self.key_spans.iter_mut().skip(idx) {
            span.key_line_start = span.key_line_start.saturating_sub(old_len);
            span.value_end = span.value_end.saturating_sub(old_len);
            span.line_number = span.line_number.saturating_sub(old_lines);
        }
        self.content_end = self.content_end.saturating_sub(old_len);
        self.buf_mutated = true;
        self.yaml_mutated = true;
    }
}

struct PatchSession<'a> {
    fm: FrontmatterState,
    body: Cow<'a, str>,
    /// Body-relative scan (`start_line_no = 1`, `base_byte_offset = 0`); stays valid across
    /// frontmatter edits because `fm.close_line_no()` is added dynamically on block diagnostics.
    body_scan: Option<ScannedMarkdownBody>,
}

impl<'a> PatchSession<'a> {
    fn new(raw: &'a str, parsed: ParsedFrontmatter) -> Self {
        let fm_buf = raw[..parsed.body_byte_start].to_owned();
        let body_slice = &raw[parsed.body_byte_start..];
        Self {
            fm: FrontmatterState {
                buf: fm_buf,
                has_bom: parsed.has_bom,
                newline: parsed.newline,
                content_start: parsed.fm_content_start,
                content_end: parsed.fm_content_end,
                key_spans: parsed.key_spans,
                fields: parsed.fields,
                buf_mutated: false,
                yaml_mutated: false,
            },
            body: Cow::Borrowed(body_slice),
            body_scan: None,
        }
    }

    fn apply_op(&mut self, op: &PatchOp) -> Result<(), FesError> {
        match op {
            PatchOp::Set { field, value } => {
                self.apply_set(field, value);
                Ok(())
            }
            PatchOp::Append { field, value } => self.apply_append(field, value),
            PatchOp::Remove { field, value } => self.apply_remove(field, value),
            PatchOp::Unset { field } => self.apply_unset(field),
            PatchOp::ReplaceSection { heading, content } => {
                self.apply_replace_section(heading, content)
            }
            PatchOp::AppendSection { heading, content } => {
                self.apply_append_section(heading, content);
                Ok(())
            }
            PatchOp::ReplaceBlock { block_id, content } => {
                self.apply_replace_block(block_id, content)
            }
            PatchOp::ReplaceBody { content } => {
                self.apply_replace_body(content);
                Ok(())
            }
        }
    }

    fn apply_set(&mut self, field: &str, value: &serde_json::Value) {
        if self.fm.fields.get(field) == Some(value) {
            return;
        }
        let nl = self.fm.newline;
        if let Some(idx) = self.fm.key_spans.iter().position(|s| s.key == field) {
            let emit_comment = self.fm.key_spans[idx].inline_comment.clone();
            let rendered = format_yaml_top_level_field(field, value, nl, emit_comment.as_deref());
            // Multi-line block collections move the inline comment onto `key: # comment` (where
            // `scan_frontmatter_key_spans` records `inline_comment: None` because the comment is
            // already part of the header line inside `span_text`).
            let next_span_comment = is_inline_yaml_value(value)
                .then_some(emit_comment)
                .flatten();
            self.fm.replace_key_span(idx, &rendered, next_span_comment);
        } else {
            let rendered = format_yaml_top_level_field(field, value, nl, None);
            self.fm.insert_new_key(field, &rendered);
        }
        self.fm.fields.insert(field.to_owned(), value.clone());
    }

    fn apply_append(&mut self, field: &str, value: &serde_json::Value) -> Result<(), FesError> {
        let mut items = match self.fm.fields.get(field) {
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
            return Ok(());
        }
        let had_existing = !items.is_empty();
        items.push(value.clone());
        if had_existing {
            if let Some(idx) = self.fm.key_spans.iter().position(|s| s.key == field) {
                let span = &self.fm.key_spans[idx];
                let span_text = &self.fm.buf[span.key_line_start..span.value_end];
                if let Some(insert) =
                    try_surgical_block_list_append(span_text, field, value, &items, self.fm.newline)
                {
                    self.fm.append_to_key_span(idx, &insert);
                    self.fm
                        .fields
                        .insert(field.to_owned(), serde_json::Value::Array(items));
                    return Ok(());
                }
            }
        }
        self.apply_set(field, &serde_json::Value::Array(items));
        Ok(())
    }

    fn apply_remove(&mut self, field: &str, value: &serde_json::Value) -> Result<(), FesError> {
        let Some(existing_val) = self.fm.fields.get(field) else {
            return Ok(());
        };
        let serde_json::Value::Array(items) = existing_val else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("cannot remove item from non-list field '{field}'"),
            ));
        };
        let Some(filtered) = fes2_model::filter_list_items_for_remove(field, items, value) else {
            return Ok(());
        };
        if filtered.is_empty() {
            return self.apply_unset(field);
        }
        if let Some(idx) = self.fm.key_spans.iter().position(|s| s.key == field) {
            let span = &self.fm.key_spans[idx];
            let span_text = &self.fm.buf[span.key_line_start..span.value_end];
            if let Some(new_span) =
                try_surgical_block_list_remove(span_text, field, items, value, &filtered)
            {
                let kept_comment = span.inline_comment.clone();
                self.fm.replace_key_span(idx, &new_span, kept_comment);
                self.fm
                    .fields
                    .insert(field.to_owned(), serde_json::Value::Array(filtered));
                return Ok(());
            }
        }
        self.apply_set(field, &serde_json::Value::Array(filtered));
        Ok(())
    }

    fn apply_unset(&mut self, field: &str) -> Result<(), FesError> {
        if matches!(field, "id" | "title" | "type") {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!("cannot unset universal required field '{field}'"),
            ));
        }
        if let Some(idx) = self.fm.key_spans.iter().position(|s| s.key == field) {
            self.fm.remove_key_span(idx);
            self.fm.fields.remove(field);
        }
        Ok(())
    }

    fn ensure_body_scanned(&mut self) -> &ScannedMarkdownBody {
        let body_ref = self.body.as_ref();
        self.body_scan.get_or_insert_with(|| {
            let lines = split_lines_with_offsets_at(body_ref, 0, 1);
            scan_markdown_body(&lines, body_ref.len())
        })
    }

    fn set_body_if_changed(&mut self, new_body: String) {
        if self.body.as_ref() != new_body {
            self.body = Cow::Owned(new_body);
            self.body_scan = None;
        }
    }

    fn apply_replace_section(
        &mut self,
        heading_query: &str,
        content: &str,
    ) -> Result<(), FesError> {
        let nl = self.fm.newline;
        self.ensure_body_scanned();
        let Some(scanned) = self.body_scan.as_ref() else {
            return Ok(());
        };
        let out =
            replace_section_in_body(&self.body, &scanned.headings, heading_query, content, nl)?;
        self.set_body_if_changed(out);
        Ok(())
    }

    fn apply_append_section(&mut self, heading_query: &str, content: &str) {
        let nl = self.fm.newline;
        self.ensure_body_scanned();
        let Some(scanned) = self.body_scan.as_ref() else {
            return;
        };
        match append_section_in_body(&self.body, &scanned.headings, heading_query, content, nl) {
            AppendSectionEdit::InExistingSection(out) => self.set_body_if_changed(out),
            AppendSectionEdit::NewTrailingSection(out) => {
                if self.body.trim().is_empty() {
                    self.fm.ensure_trailing_newline();
                }
                self.set_body_if_changed(out);
            }
        }
    }

    fn apply_replace_block(&mut self, block_id: &str, content: &str) -> Result<(), FesError> {
        let nl = self.fm.newline;
        let line_offset = self.fm.close_line_no();
        self.ensure_body_scanned();
        let Some(scanned) = self.body_scan.as_ref() else {
            return Ok(());
        };
        let out = replace_block_in_body(
            &self.body,
            &scanned.blocks,
            block_id,
            content,
            nl,
            line_offset,
        )?;
        self.set_body_if_changed(out);
        Ok(())
    }

    fn apply_replace_body(&mut self, content: &str) {
        if !content.is_empty() {
            self.fm.ensure_trailing_newline();
        }
        self.set_body_if_changed(content.to_owned());
    }

    fn finish(
        mut self,
        raw: &str,
        initial_fields: &BTreeMap<String, serde_json::Value>,
        ops: &[PatchOp],
    ) -> Result<PatchedDocument, FesError> {
        let content = if !self.fm.buf_mutated && matches!(self.body, Cow::Borrowed(_)) {
            raw.to_owned()
        } else {
            let mut buf = String::with_capacity(self.fm.buf.len() + self.body.len());
            buf.push_str(&self.fm.buf);
            buf.push_str(&self.body);
            buf
        };
        let changed = content != raw;
        if self.fm.yaml_mutated {
            let fm_slice = &self.fm.buf[self.fm.content_start..self.fm.content_end];
            let reparsed_fields = parse_frontmatter_values(fm_slice)?;
            verify_untouched_frontmatter_keys(initial_fields, &reparsed_fields, ops)?;
            if reparsed_fields != self.fm.fields {
                return Err(FesError::new(
                    ErrorCode::ValidationFailed,
                    "post-patch semantic invariant violated: emitted frontmatter did not round-trip to expected field values",
                ));
            }
            self.fm.fields = reparsed_fields;
        }
        let close_line_no = self.fm.close_line_no();
        let body_byte_start = self.fm.buf.len();
        let parsed = LazyParsedEntry {
            raw: content.clone(),
            has_bom: self.fm.has_bom,
            newline: self.fm.newline,
            fm_content_start: self.fm.content_start,
            fm_content_end: self.fm.content_end,
            body_byte_start,
            frontmatter_lines: (1, close_line_no),
            key_spans: self.fm.key_spans,
            fields: self.fm.fields,
            full_cache: OnceLock::new(),
        };
        Ok(PatchedDocument {
            content,
            changed,
            parsed,
        })
    }
}
