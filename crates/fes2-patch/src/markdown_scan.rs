use crate::document::{split_lines_with_offsets, BlockSpan, HeadingSpan, RawLine, WikilinkRef};
use fes2_model::EntryId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WikilinkSpan {
    pub(crate) kb: Option<String>,
    pub(crate) target_id: String,
    pub(crate) raw_target: String,
    pub(crate) anchor: Option<String>,
    pub(crate) line: usize,
    pub(crate) target_byte_start: usize,
    pub(crate) target_byte_end: usize,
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

fn is_fence_delimiter_line(fence: &mut Option<FenceState>, line: &str) -> bool {
    let Some((ch, len, rest)) = parse_fence_line(line) else {
        return false;
    };
    match *fence {
        Some(open) => {
            if ch == open.ch && len >= open.len && rest.trim().is_empty() {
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

pub(crate) fn scan_markdown_body(
    body_lines: &[RawLine<'_>],
    doc_byte_len: usize,
) -> (Vec<HeadingSpan>, Vec<BlockSpan>, Vec<WikilinkRef>) {
    let mut headings: Vec<HeadingSpan> = Vec::new();
    let mut blocks = Vec::new();
    let mut wikilinks = Vec::new();
    let mut fence = None;
    let mut prev_blank = true;
    let mut in_indented = false;

    for line in body_lines {
        if is_fence_delimiter_line(&mut fence, line.text) || fence.is_some() {
            prev_blank = false;
            in_indented = false;
            continue;
        }
        if is_indented_code_line(&mut prev_blank, &mut in_indented, line.text) {
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line.text) {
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
        }
        if let Some(block_id) = parse_trailing_block_id(line.text) {
            blocks.push(BlockSpan {
                id: block_id,
                line: line.line_no,
                byte_start: line.byte_start,
                byte_end: line.byte_end,
            });
        }
        extract_line_wikilinks(line, &mut wikilinks);
    }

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

    (headings, blocks, wikilinks)
}

fn parse_atx_heading(line: &str) -> Option<(u8, &str)> {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.starts_with(' ') {
            let title = rest.trim();
            if !title.is_empty() {
                return u8::try_from(hashes).ok().map(|lvl| (lvl, title));
            }
        }
    }
    None
}

fn parse_trailing_block_id(line: &str) -> Option<String> {
    let trimmed = line.trim_end();
    let (_, tail) = trimmed.rsplit_once(" ^")?;
    if !tail.is_empty()
        && tail
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(tail.to_owned())
    } else {
        None
    }
}

fn extract_line_wikilinks(line: &RawLine<'_>, out: &mut Vec<WikilinkRef>) {
    for span in scan_line_wikilink_spans(line) {
        out.push(WikilinkRef {
            kb: span.kb,
            target_id: span.target_id,
            anchor: span.anchor,
            line: span.line,
        });
    }
}

pub(crate) fn scan_body_wikilink_spans(raw: &str) -> Vec<WikilinkSpan> {
    let lines = split_lines_with_offsets(raw);
    let body_start_idx = find_body_start_line_idx(raw, &lines);
    let mut out = Vec::new();
    let mut fence = None;
    let mut prev_blank = true;
    let mut in_indented = false;
    for line in &lines[body_start_idx..] {
        if is_fence_delimiter_line(&mut fence, line.text) || fence.is_some() {
            prev_blank = false;
            in_indented = false;
            continue;
        }
        if is_indented_code_line(&mut prev_blank, &mut in_indented, line.text) {
            continue;
        }
        out.extend(scan_line_wikilink_spans(line));
    }
    out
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

fn has_matching_backtick_run(rest: &str, target_len: usize) -> bool {
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == target_len {
                return true;
            }
            i += run;
        } else {
            i += 1;
        }
    }
    false
}

fn scan_line_wikilink_spans(line: &RawLine<'_>) -> Vec<WikilinkSpan> {
    let mut out = Vec::new();
    let text = line.text;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut in_code: Option<usize> = None;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            match in_code {
                Some(open_len) if run == open_len => in_code = None,
                Some(_) => {}
                None if has_matching_backtick_run(&text[(i + run)..], run) => {
                    in_code = Some(run);
                }
                None => {}
            }
            i += run;
            continue;
        }
        if in_code.is_none() && text[i..].starts_with("[[") {
            let backslashes = bytes[..i].iter().rev().take_while(|&&b| b == b'\\').count();
            if backslashes % 2 == 1 {
                i += 2;
                continue;
            }
            let after_open_offset = i + 2;
            let after_open = &text[after_open_offset..];
            if let Some(close) = after_open.find("]]") {
                let inner = &after_open[..close];
                if let Some(inner_open) = inner.find("[[") {
                    i = after_open_offset + inner_open;
                    continue;
                }
                if !inner.contains('`') {
                    if let Some(span) = parse_wikilink_span(
                        inner,
                        line.byte_start + after_open_offset,
                        line.line_no,
                    ) {
                        out.push(span);
                    }
                    i = after_open_offset + close + 2;
                    continue;
                }
            } else {
                break;
            }
        }
        if let Some(ch) = text[i..].chars().next() {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn parse_wikilink_span(
    inner: &str,
    inner_byte_start: usize,
    line_no: usize,
) -> Option<WikilinkSpan> {
    let before_alias_end = inner.find('|').unwrap_or(inner.len());
    let before_alias = &inner[..before_alias_end];
    if before_alias.trim().is_empty() {
        return None;
    }
    let (target_part, anchor) = if let Some(pos) = before_alias.find(['#', '^']) {
        (&before_alias[..pos], Some(before_alias[pos..].to_owned()))
    } else {
        (before_alias, None)
    };
    let raw_target = target_part.trim();
    if raw_target.is_empty() {
        return None;
    }
    let lead_ws = target_part.len() - target_part.trim_start().len();
    let target_byte_start = inner_byte_start + lead_ws;
    let target_byte_end = target_byte_start + raw_target.len();

    let (kb, raw_id) = if let Some((k, id_str)) = raw_target.split_once(':') {
        let kt = k.trim();
        if kt.is_empty() {
            (None, raw_target)
        } else {
            (Some(kt.to_owned()), id_str.trim())
        }
    } else {
        (None, raw_target)
    };
    let clean_id = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
    if clean_id.is_empty() {
        return None;
    }
    Some(WikilinkSpan {
        kb,
        target_id: clean_id.to_owned(),
        raw_target: raw_target.to_owned(),
        anchor,
        line: line_no,
        target_byte_start,
        target_byte_end,
    })
}
