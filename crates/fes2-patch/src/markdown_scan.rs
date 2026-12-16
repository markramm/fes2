use crate::document::{BlockSpan, HeadingSpan, RawLine, WikilinkRef};
use fes2_model::EntryId;

pub(crate) fn scan_markdown_body(
    body_lines: &[RawLine<'_>],
    doc_byte_len: usize,
) -> (Vec<HeadingSpan>, Vec<BlockSpan>, Vec<WikilinkRef>) {
    let mut headings: Vec<HeadingSpan> = Vec::new();
    let mut blocks = Vec::new();
    let mut wikilinks = Vec::new();
    let mut in_fence = false;

    for line in body_lines {
        let trimmed = line.text.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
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
        extract_line_wikilinks(line.text, line.line_no, &mut wikilinks);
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

fn extract_line_wikilinks(line: &str, line_no: usize, out: &mut Vec<WikilinkRef>) {
    let stripped = strip_inline_backticks(line);
    let mut rest = stripped.as_str();
    while let Some(start) = rest.find("[[") {
        let after_open = &rest[(start + 2)..];
        let Some(close) = after_open.find("]]") else {
            break;
        };
        let inner = &after_open[..close];
        if let Some(wref) = parse_wikilink_inner(inner, line_no) {
            out.push(wref);
        }
        rest = &after_open[(close + 2)..];
    }
}

fn strip_inline_backticks(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    for ch in line.chars() {
        if ch == '`' {
            in_code = !in_code;
        } else if !in_code {
            out.push(ch);
        }
    }
    out
}

fn parse_wikilink_inner(inner: &str, line_no: usize) -> Option<WikilinkRef> {
    let before_alias = inner.split('|').next()?.trim();
    if before_alias.is_empty() {
        return None;
    }
    let (target_part, anchor) = if let Some((lhs, heading)) = before_alias.split_once('#') {
        (lhs, Some(format!("#{heading}")))
    } else if let Some((lhs, blk)) = before_alias.split_once('^') {
        (lhs, Some(format!("^{blk}")))
    } else {
        (before_alias, None)
    };
    let (kb, raw_id) = if let Some((k, id_str)) = target_part.split_once(':') {
        (Some(k.trim().to_owned()), id_str.trim())
    } else {
        (None, target_part.trim())
    };
    let clean_id = raw_id.strip_suffix(".md").unwrap_or(raw_id).trim();
    if clean_id.is_empty() {
        return None;
    }
    Some(WikilinkRef {
        kb,
        target_id: clean_id.to_owned(),
        anchor,
        line: line_no,
    })
}
