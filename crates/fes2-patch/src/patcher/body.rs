//! Body edits: replace or append to the section under a heading, and replace the block that
//! carries a `^block-id`, keeping the entry's line endings and the block's marker.

use crate::document::{find_unique_block_in_slice, BlockSpan, HeadingSpan};
use crate::markdown_scan::{find_trailing_thematic_break_offset, is_closing_fence_line};
use fes2_model::{EntryId, ErrorCode, FesError};

pub(crate) fn replace_section_in_body(
    body: &str,
    headings: &[HeadingSpan],
    heading_query: &str,
    content: &str,
    nl: &str,
) -> Result<String, FesError> {
    let target_slug = EntryId::slugify(heading_query);
    let Some(h) = headings
        .iter()
        .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(heading_query))
    else {
        return Err(FesError::new(
            ErrorCode::NotFound,
            format!("heading '{heading_query}' not found in entry"),
        ));
    };
    let clean = normalize_newlines(content.trim_matches(['\n', '\r']), nl);
    let replacement = if clean.is_empty() {
        nl.to_owned()
    } else {
        format!("{nl}{clean}{nl}{nl}")
    };
    let mut out = String::with_capacity(body.len() + replacement.len());
    out.push_str(&body[..h.content_byte_start]);
    out.push_str(&replacement);
    out.push_str(&body[h.subtree_byte_end..]);
    Ok(out)
}

pub(crate) enum AppendSectionEdit {
    InExistingSection(String),
    NewTrailingSection(String),
}

pub(crate) fn append_section_in_body(
    body: &str,
    headings: &[HeadingSpan],
    heading_query: &str,
    content: &str,
    nl: &str,
) -> AppendSectionEdit {
    let target_slug = EntryId::slugify(heading_query);
    let clean = normalize_newlines(content.trim_matches(['\n', '\r']), nl);
    if let Some(h) = headings
        .iter()
        .find(|h| h.slug == target_slug || h.title.eq_ignore_ascii_case(heading_query))
    {
        let section_raw = &body[h.content_byte_start..h.subtree_byte_end];
        let mut out = String::with_capacity(body.len() + clean.len() + 12);
        out.push_str(&body[..h.content_byte_start]);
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
        out.push_str(&body[h.subtree_byte_end..]);
        AppendSectionEdit::InExistingSection(out)
    } else if body.trim().is_empty() {
        AppendSectionEdit::NewTrailingSection(format!("{nl}## {heading_query}{nl}{nl}{clean}{nl}"))
    } else {
        let mut out = body.trim_end().to_owned();
        out.push_str(&format!("{nl}{nl}## {heading_query}{nl}{nl}{clean}{nl}"));
        AppendSectionEdit::NewTrailingSection(out)
    }
}

pub(crate) fn replace_block_in_body(
    body: &str,
    blocks: &[BlockSpan],
    block_id: &str,
    content: &str,
    nl: &str,
    line_offset: usize,
) -> Result<String, FesError> {
    let clean_id = block_id.trim_start_matches('^');
    let blk = find_unique_block_in_slice(blocks, clean_id, line_offset)?;
    let clean_text = normalize_newlines(content.trim_end_matches(['\n', '\r']), nl);
    let raw_block = &body[blk.byte_start..blk.byte_end];
    let with_marker = format_block_replacement(&clean_text, raw_block, clean_id, nl);
    let mut out = String::with_capacity(body.len() + with_marker.len());
    out.push_str(&body[..blk.byte_start]);
    out.push_str(&with_marker);
    out.push_str(&body[blk.byte_end..]);
    Ok(out)
}

fn format_block_replacement(clean_text: &str, raw_block: &str, clean_id: &str, nl: &str) -> String {
    if ends_with_block_marker(clean_text, clean_id) {
        format!("{clean_text}{nl}")
    } else if clean_text.trim().is_empty() {
        format!("^{clean_id}{nl}")
    } else if last_line_is_fence_delimiter(clean_text) {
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
