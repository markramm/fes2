//! Scans an entry's Markdown body for headings, `^block-id` blocks, wikilinks, relative Markdown
//! links and asset embeds,
//! ignoring fenced and indented code and HTML comments.

use crate::document::{split_lines_with_offsets, BlockSpan, HeadingSpan, RawLine, WikilinkRef};
use crate::markdown_embeds::{
    scan_line_links_and_embeds, scan_line_wikilink_spans, AssetEmbedRef, WikilinkSpan,
};
use crate::markdown_file_links::{scan_line_file_links, FileLinkSpan};
use crate::markdown_links::{scan_line_markdown_links, MarkdownLinkRef};
use fes2_model::EntryId;

pub(crate) struct ScannedMarkdownBody {
    pub(crate) headings: Vec<HeadingSpan>,
    pub(crate) blocks: Vec<BlockSpan>,
    pub(crate) wikilinks: Vec<WikilinkRef>,
    pub(crate) markdown_links: Vec<MarkdownLinkRef>,
    pub(crate) asset_embeds: Vec<AssetEmbedRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FenceState {
    ch: u8,
    len: usize,
}

fn parse_fence_line(line: &str) -> Option<(u8, usize, &str)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let first = *trimmed.as_bytes().first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let run = trimmed.bytes().take_while(|&b| b == first).count();
    if run < 3 {
        return None;
    }
    Some((first, run, &trimmed[run..]))
}

pub(crate) fn is_closing_fence_line(line: &str) -> bool {
    parse_fence_line(line).is_some_and(|(_, _, rest)| rest.bytes().all(|b| b == b' ' || b == b'\t'))
}

fn is_fence_delimiter_line(fence: &mut Option<FenceState>, line: &str) -> bool {
    let Some((ch, len, rest)) = parse_fence_line(line) else {
        return false;
    };
    match *fence {
        Some(open) => {
            if ch == open.ch && len >= open.len && rest.bytes().all(|b| b == b' ' || b == b'\t') {
                *fence = None;
                true
            } else {
                false
            }
        }
        None => {
            // Backtick fence info strings cannot contain backticks (distinguishes inline ```code```).
            if ch == b'`' && rest.contains('`') {
                return false;
            }
            *fence = Some(FenceState { ch, len });
            true
        }
    }
}

fn is_list_item_prefix(trimmed: &str) -> bool {
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return true;
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits) {
        let rest = &trimmed.as_bytes()[digits..];
        return rest.starts_with(b". ") || rest.starts_with(b") ");
    }
    false
}

fn is_list_item_interrupting_paragraph(trimmed: &str) -> bool {
    trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
        || trimmed.starts_with("1. ")
        || trimmed.starts_with("1) ")
}

fn is_html_comment_line(in_comment: &mut bool, line: &str) -> bool {
    if *in_comment {
        if line.contains("-->") {
            *in_comment = false;
        }
        return true;
    }
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let trimmed = &line[leading_spaces..];
    if let Some(after_open) = trimmed.strip_prefix("<!--") {
        if !after_open.contains("-->") {
            *in_comment = true;
        }
        return true;
    }
    false
}

fn is_indented_code_line(prev_blank: &mut bool, in_indented: &mut bool, line: &str) -> bool {
    if line.trim().is_empty() {
        *in_indented = false;
        *prev_blank = true;
        return false;
    }
    let starts_indented = line.starts_with('\t') || line.starts_with("    ");
    let is_code = if starts_indented
        && (*prev_blank || *in_indented)
        && !is_list_item_prefix(line.trim_start())
    {
        *in_indented = true;
        true
    } else {
        *in_indented = false;
        false
    };
    *prev_blank = false;
    is_code
}

#[derive(Debug, Default)]
struct BlockAccum {
    block_start: Option<(usize, usize)>,
    list_item_start: Option<(usize, usize)>,
    fence_start: Option<(usize, usize)>,
    closed_fence_start: Option<(usize, usize)>,
}

impl BlockAccum {
    fn reset_prose(&mut self) {
        self.block_start = None;
        self.list_item_start = None;
        self.closed_fence_start = None;
    }
}

#[derive(Debug, PartialEq, Eq)]
enum BlockIdMatch {
    Trailing(String),
    Standalone(String),
}

fn is_thematic_break(line: &str) -> bool {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let trimmed = line[leading_spaces..].trim_end_matches([' ', '\t']);
    let Some(&marker) = trimmed.as_bytes().first() else {
        return false;
    };
    if !matches!(marker, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for b in trimmed.bytes() {
        if b == marker {
            count += 1;
        } else if !matches!(b, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

fn push_block_span(
    blocks: &mut Vec<BlockSpan>,
    acc: &mut BlockAccum,
    line: &RawLine<'_>,
    matched: BlockIdMatch,
) {
    let (id, (start_line, byte_start)) = match matched {
        BlockIdMatch::Standalone(id) => {
            let start = acc
                .block_start
                .or(acc.closed_fence_start)
                .unwrap_or((line.line_no, line.byte_start));
            (id, start)
        }
        BlockIdMatch::Trailing(id) => {
            let trimmed = line.text.trim_start();
            let starts_list_item = if acc.block_start.is_some() && acc.list_item_start.is_none() {
                is_list_item_interrupting_paragraph(trimmed)
            } else {
                is_list_item_prefix(trimmed)
            };
            if starts_list_item {
                acc.list_item_start = Some((line.line_no, line.byte_start));
            }
            let start = acc
                .list_item_start
                .or(acc.block_start)
                .unwrap_or((line.line_no, line.byte_start));
            (id, start)
        }
    };
    blocks.push(BlockSpan {
        id,
        start_line,
        end_line: line.line_no,
        byte_start,
        byte_end: line.byte_end,
    });
    acc.reset_prose();
}

fn push_heading_span(
    headings: &mut Vec<HeadingSpan>,
    blocks: &mut Vec<BlockSpan>,
    line: &RawLine<'_>,
    (level, title): (u8, &str),
    doc_byte_len: usize,
) {
    let slug = EntryId::slugify(title);
    headings.push(HeadingSpan {
        level,
        title: title.to_owned(),
        slug,
        start_line: line.line_no,
        end_line: line.line_no,
        heading_byte_start: line.byte_start,
        content_byte_start: line.byte_end,
        subtree_byte_end: doc_byte_len,
    });
    if let Some(BlockIdMatch::Trailing(block_id)) = parse_block_id(line.text) {
        blocks.push(BlockSpan {
            id: block_id,
            start_line: line.line_no,
            end_line: line.line_no,
            byte_start: line.byte_start,
            byte_end: line.byte_end,
        });
    }
}

pub(crate) fn scan_markdown_body(
    body_lines: &[RawLine<'_>],
    doc_byte_len: usize,
) -> ScannedMarkdownBody {
    #[cfg(test)]
    crate::document::record_body_scan();
    let mut headings: Vec<HeadingSpan> = Vec::new();
    let mut blocks = Vec::new();
    let mut wikilinks = Vec::new();
    let mut markdown_links = Vec::new();
    let mut asset_embeds = Vec::new();
    let mut fence = None;
    let mut prev_blank = true;
    let mut in_indented = false;
    let mut in_html_comment = false;
    let mut acc = BlockAccum::default();

    for line in body_lines {
        if in_html_comment {
            let _ = is_html_comment_line(&mut in_html_comment, line.text);
            acc.reset_prose();
            prev_blank = !in_html_comment;
            in_indented = false;
            continue;
        }
        let was_in_fence = fence.is_some();
        if is_fence_delimiter_line(&mut fence, line.text) || fence.is_some() {
            if !was_in_fence && fence.is_some() {
                acc.fence_start = Some((line.line_no, line.byte_start));
                acc.closed_fence_start = None;
            } else if was_in_fence && fence.is_none() {
                acc.closed_fence_start = acc.fence_start.take();
            }
            acc.block_start = None;
            acc.list_item_start = None;
            prev_blank = fence.is_none();
            in_indented = false;
            continue;
        }
        if line.text.trim().is_empty() {
            prev_blank = true;
            in_indented = false;
            acc.reset_prose();
            continue;
        }
        if is_indented_code_line(&mut prev_blank, &mut in_indented, line.text) {
            acc.reset_prose();
            continue;
        }
        if is_html_comment_line(&mut in_html_comment, line.text) {
            acc.reset_prose();
            prev_blank = !in_html_comment;
            in_indented = false;
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line.text) {
            push_heading_span(
                &mut headings,
                &mut blocks,
                line,
                (level, title),
                doc_byte_len,
            );
            extract_line_links_and_embeds(
                line,
                &mut wikilinks,
                &mut markdown_links,
                &mut asset_embeds,
            );
            acc.reset_prose();
            continue;
        }
        if is_thematic_break(line.text) {
            acc.reset_prose();
            continue;
        }
        extract_line_links_and_embeds(line, &mut wikilinks, &mut markdown_links, &mut asset_embeds);
        if let Some(matched) = parse_block_id(line.text) {
            push_block_span(&mut blocks, &mut acc, line, matched);
        } else {
            acc.closed_fence_start = None;
            let trimmed = line.text.trim_start();
            let starts_list_item = if acc.block_start.is_some() && acc.list_item_start.is_none() {
                is_list_item_interrupting_paragraph(trimmed)
            } else {
                is_list_item_prefix(trimmed)
            };
            if acc.block_start.is_none() {
                acc.block_start = Some((line.line_no, line.byte_start));
            }
            if starts_list_item {
                acc.list_item_start = Some((line.line_no, line.byte_start));
            }
        }
    }

    finalize_heading_subtrees(&mut headings, body_lines, doc_byte_len);
    ScannedMarkdownBody {
        headings,
        blocks,
        wikilinks,
        markdown_links,
        asset_embeds,
    }
}

fn finalize_heading_subtrees(
    headings: &mut [HeadingSpan],
    body_lines: &[RawLine<'_>],
    doc_byte_len: usize,
) {
    let last_doc_line = body_lines.last().map_or(1, |l| l.line_no);
    for i in 0..headings.len() {
        let current_level = headings[i].level;
        let mut end_byte = doc_byte_len;
        let mut end_line = last_doc_line;
        for next in headings.iter().skip(i + 1) {
            if next.level <= current_level {
                end_byte = next.heading_byte_start;
                end_line = next
                    .start_line
                    .saturating_sub(1)
                    .max(headings[i].start_line);
                break;
            }
        }
        headings[i].subtree_byte_end = end_byte;
        headings[i].end_line = end_line;
    }
}

fn parse_atx_heading(line: &str) -> Option<(u8, &str)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if rest.starts_with(' ') || rest.starts_with('\t') {
            let title = rest.trim();
            if !title.is_empty() {
                return u8::try_from(hashes).ok().map(|lvl| (lvl, title));
            }
        }
    }
    None
}

fn is_valid_block_id(token: &str) -> bool {
    let bytes = token.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && bytes.iter().any(u8::is_ascii_alphabetic)
}

fn parse_block_id(line: &str) -> Option<BlockIdMatch> {
    let trimmed_end = line.trim_end_matches([' ', '\t']);
    let trimmed = trimmed_end.trim_start_matches([' ', '\t']);
    if let Some(tail) = trimmed.strip_prefix('^') {
        if is_valid_block_id(tail) {
            return Some(BlockIdMatch::Standalone(tail.to_owned()));
        }
        return None;
    }
    let (before, tail) = trimmed_end.rsplit_once('^')?;
    let preceded_by_ws = before
        .bytes()
        .last()
        .is_some_and(|b| b == b' ' || b == b'\t');
    if preceded_by_ws && is_valid_block_id(tail) {
        Some(BlockIdMatch::Trailing(tail.to_owned()))
    } else {
        None
    }
}

fn extract_line_links_and_embeds(
    line: &RawLine<'_>,
    out_links: &mut Vec<WikilinkRef>,
    out_markdown_links: &mut Vec<MarkdownLinkRef>,
    out_embeds: &mut Vec<AssetEmbedRef>,
) {
    out_markdown_links.extend(scan_line_markdown_links(line));
    let scanned = scan_line_links_and_embeds(line);
    for span in scanned.wikilinks {
        out_links.push(WikilinkRef {
            kb: span.kb,
            target_id: span.target_id,
            anchor: span.anchor,
            line: span.line,
        });
    }
    out_embeds.extend(scanned.asset_embeds);
}

/// Every link in an entry's body, with the byte range of its target.
#[derive(Default)]
pub(crate) struct BodyLinkSpans {
    pub(crate) wikilinks: Vec<WikilinkSpan>,
    pub(crate) markdown_links: Vec<MarkdownLinkRef>,
    pub(crate) file_links: Vec<FileLinkSpan>,
}

pub(crate) fn scan_body_link_spans(raw: &str) -> BodyLinkSpans {
    let lines = split_lines_with_offsets(raw);
    let body_start_idx = find_body_start_line_idx(raw, &lines);
    let mut out = BodyLinkSpans::default();
    let mut fence = None;
    let mut prev_blank = true;
    let mut in_indented = false;
    let mut in_html_comment = false;
    for line in &lines[body_start_idx..] {
        if in_html_comment {
            let _ = is_html_comment_line(&mut in_html_comment, line.text);
            prev_blank = !in_html_comment;
            in_indented = false;
            continue;
        }
        if is_fence_delimiter_line(&mut fence, line.text) || fence.is_some() {
            prev_blank = fence.is_none();
            in_indented = false;
            continue;
        }
        if is_indented_code_line(&mut prev_blank, &mut in_indented, line.text) {
            continue;
        }
        if is_html_comment_line(&mut in_html_comment, line.text) {
            prev_blank = !in_html_comment;
            in_indented = false;
            continue;
        }
        out.wikilinks.extend(scan_line_wikilink_spans(line));
        out.markdown_links.extend(scan_line_markdown_links(line));
        out.file_links.extend(scan_line_file_links(line));
    }
    out
}

pub(crate) fn scan_body_wikilink_spans(raw: &str) -> Vec<WikilinkSpan> {
    scan_body_link_spans(raw).wikilinks
}

fn find_body_start_line_idx(raw: &str, lines: &[RawLine<'_>]) -> usize {
    let Some(first) = lines.first() else {
        return 0;
    };
    let bom_len = if raw.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let first_clean = if bom_len > 0 && first.text.len() >= bom_len {
        &first.text[bom_len..]
    } else {
        first.text
    };
    if first_clean.trim_end() != "---" {
        return 0;
    }
    for (idx, line) in lines.iter().enumerate().skip(1) {
        if line.text.trim_end() == "---" {
            return idx + 1;
        }
    }
    0
}

fn is_hyphen_thematic_break(line: &str) -> bool {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    leading_spaces <= 3 && line[leading_spaces..].starts_with('-')
}

fn is_non_paragraph_block_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with('>')
        || is_list_item_prefix(trimmed)
        || parse_atx_heading(line).is_some()
        || is_thematic_break(line)
}

/// Returns the byte offset within `section_raw` of a trailing thematic break line
/// (`---`, `***`, or `___`) when it is the last non-blank line of the section and lies
/// outside fenced code blocks, indented code blocks, HTML comments, and setext headings.
pub(crate) fn find_trailing_thematic_break_offset(section_raw: &str) -> Option<usize> {
    let lines = split_lines_with_offsets(section_raw);
    let mut fence = None;
    let mut prev_blank = true;
    let mut in_indented = false;
    let mut in_html_comment = false;
    let mut prev_paragraph_line = false;
    let mut last_non_blank: Option<(usize, bool)> = None;

    for line in &lines {
        if in_html_comment {
            let _ = is_html_comment_line(&mut in_html_comment, line.text);
            if !line.text.trim().is_empty() {
                last_non_blank = Some((line.byte_start, false));
            }
            prev_blank = !in_html_comment;
            in_indented = false;
            prev_paragraph_line = false;
            continue;
        }
        if is_fence_delimiter_line(&mut fence, line.text) || fence.is_some() {
            if !line.text.trim().is_empty() {
                last_non_blank = Some((line.byte_start, false));
            }
            prev_blank = fence.is_none();
            in_indented = false;
            prev_paragraph_line = false;
            continue;
        }
        if line.text.trim().is_empty() {
            prev_blank = true;
            in_indented = false;
            prev_paragraph_line = false;
            continue;
        }
        if is_indented_code_line(&mut prev_blank, &mut in_indented, line.text) {
            last_non_blank = Some((line.byte_start, false));
            prev_paragraph_line = false;
            continue;
        }
        if is_html_comment_line(&mut in_html_comment, line.text) {
            last_non_blank = Some((line.byte_start, false));
            prev_blank = !in_html_comment;
            in_indented = false;
            prev_paragraph_line = false;
            continue;
        }
        if is_thematic_break(line.text) {
            let is_setext_underline = prev_paragraph_line && is_hyphen_thematic_break(line.text);
            last_non_blank = Some((line.byte_start, !is_setext_underline));
            prev_paragraph_line = false;
        } else {
            last_non_blank = Some((line.byte_start, false));
            prev_paragraph_line = !is_non_paragraph_block_line(line.text);
        }
    }
    if fence.is_some() {
        return None;
    }
    last_non_blank.and_then(|(offset, is_hr)| is_hr.then_some(offset))
}
