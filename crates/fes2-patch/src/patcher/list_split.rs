//! Removes named sub-keys from items of a frontmatter list field such as `sources:` or
//! `claims:`. Every other byte stays as written: key order, comments, quoting and the spelling
//! of numbers (`2935308.00`). The result is re-parsed and checked against the expected items.

use crate::document::parse_frontmatter_only;
use crate::patcher::list_split_flow::{strip_flow_mapping_in_text, try_strip_flow_sequence_field};
use fes2_model::FesError;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Surgically removes declared sub-keys from specific list items of a top-level YAML
/// block-sequence field inside Markdown frontmatter.
///
/// Returns `Ok(Some(new_raw))` when surgical editing succeeded and passed full frontmatter
/// semantic verification against `expected_items`, or `Ok(None)` when the field uses flow
/// syntax or an unsupported layout so the caller can fall back safely.
pub fn try_surgical_strip_list_item_subkeys(
    raw: &str,
    field: &str,
    removals: &BTreeMap<usize, BTreeSet<String>>,
    expected_items: &[Value],
) -> Result<Option<String>, FesError> {
    if removals.is_empty() {
        return Ok(Some(raw.to_owned()));
    }
    let parsed_before = parse_frontmatter_only(raw)?;
    let Some(span) = parsed_before.key_spans.iter().find(|s| s.key == field) else {
        return Ok(None);
    };
    let field_text = &raw[span.key_line_start..span.value_end];
    let lines: Vec<&str> = field_text.split_inclusive('\n').collect();
    if lines.is_empty() {
        return Ok(None);
    }

    let rebuilt = if header_line_is_block_start(lines[0], field) {
        let Some((seq_indent, item_ranges)) = split_block_sequence_items(&lines) else {
            return Ok(None);
        };
        if item_ranges.len() != expected_items.len() {
            return Ok(None);
        }
        let mut buf = String::with_capacity(field_text.len());
        buf.push_str(lines[0]);
        let mut cursor = 1usize;
        for (idx, &(start, end)) in item_ranges.iter().enumerate() {
            for &gap in &lines[cursor..start] {
                buf.push_str(gap);
            }
            if let Some(subkeys) = removals.get(&idx).filter(|s| !s.is_empty()) {
                let Some(edited) = strip_item_subkeys(&lines[start..end], seq_indent, subkeys)
                else {
                    return Ok(None);
                };
                buf.push_str(&edited);
            } else {
                for &line in &lines[start..end] {
                    buf.push_str(line);
                }
            }
            cursor = end;
        }
        for &tail in &lines[cursor..] {
            buf.push_str(tail);
        }
        buf
    } else if let Some(flow_rebuilt) =
        try_strip_flow_sequence_field(field_text, field, removals, expected_items.len())
    {
        flow_rebuilt
    } else {
        return Ok(None);
    };

    let mut candidate = String::with_capacity(raw.len());
    candidate.push_str(&raw[..span.key_line_start]);
    candidate.push_str(&rebuilt);
    candidate.push_str(&raw[span.value_end..]);

    if !verify_surgical_strip_oracle(&parsed_before.fields, &candidate, field, removals) {
        return Ok(None);
    }
    Ok(Some(candidate))
}

fn verify_surgical_strip_oracle(
    before_fields: &BTreeMap<String, Value>,
    candidate: &str,
    field: &str,
    removals: &BTreeMap<usize, BTreeSet<String>>,
) -> bool {
    let Ok(after) = parse_frontmatter_only(candidate) else {
        return false;
    };
    if after.fields.len() != before_fields.len() {
        return false;
    }
    for (k, before_val) in before_fields {
        if k == field {
            let Some(Value::Array(orig_items)) = Some(before_val) else {
                return false;
            };
            let mut expected = orig_items.clone();
            for (idx, subkeys) in removals {
                let Some(obj) = expected.get_mut(*idx).and_then(Value::as_object_mut) else {
                    return false;
                };
                for sk in subkeys {
                    obj.remove(sk);
                }
            }
            if after.fields.get(k) != Some(&Value::Array(expected)) {
                return false;
            }
        } else if after.fields.get(k) != Some(before_val) {
            return false;
        }
    }
    true
}

fn line_indent(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn is_blank_or_comment(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed.starts_with('#')
}

fn header_line_is_block_start(line: &str, field: &str) -> bool {
    let trimmed = line.trim_end_matches(['\r', '\n']);
    let Some(rest) = trimmed.strip_prefix(field) else {
        return false;
    };
    let Some(after_colon) = rest.trim_start().strip_prefix(':') else {
        return false;
    };
    let tail = after_colon.trim();
    tail.is_empty() || tail.starts_with('#')
}

fn is_block_scalar_indicator(val_part: &str) -> bool {
    let stripped = match val_part.find(" #") {
        Some(pos) => val_part[..pos].trim(),
        None => val_part.trim(),
    };
    let mut chars = stripped.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '|' | '>') {
        return false;
    }
    chars.all(|c| matches!(c, '-' | '+' | '1'..='9'))
}

fn is_seq_item_start(line: &str, indent: usize) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() <= indent || line_indent(line) != indent || bytes[indent] != b'-' {
        return false;
    }
    matches!(
        bytes.get(indent + 1).copied(),
        None | Some(b' ' | b'\n' | b'\r')
    )
}

fn split_block_sequence_items(lines: &[&str]) -> Option<(usize, Vec<(usize, usize)>)> {
    let first_idx = (1..lines.len()).find(|&i| !is_blank_or_comment(lines[i]))?;
    let seq_indent = line_indent(lines[first_idx]);
    if !is_seq_item_start(lines[first_idx], seq_indent) {
        return None;
    }

    let mut starts = Vec::new();
    let mut block_scalar_indent: Option<usize> = None;
    for (i, &line) in lines.iter().enumerate().skip(1) {
        if let Some(owner_indent) = block_scalar_indent {
            if line.trim().is_empty() || line_indent(line) > owner_indent {
                continue;
            }
            block_scalar_indent = None;
        }
        if is_blank_or_comment(line) {
            continue;
        }
        let ind = line_indent(line);
        if ind < seq_indent {
            return None;
        }
        if ind == seq_indent && is_seq_item_start(line, seq_indent) {
            starts.push(i);
            let after_dash = &line[seq_indent + 1..];
            if let Some((_, val_part)) = parse_mapping_key_line(after_dash.trim_start()) {
                if is_block_scalar_indicator(val_part) {
                    let key_col =
                        seq_indent + 1 + after_dash.bytes().take_while(|&b| b == b' ').count();
                    block_scalar_indent = Some(key_col);
                }
            }
        } else if let Some((_, val_part)) = parse_mapping_key_line(line.trim_start()) {
            if is_block_scalar_indicator(val_part) {
                block_scalar_indent = Some(ind);
            }
        }
    }

    let mut ranges = Vec::with_capacity(starts.len());
    for (pos, &start) in starts.iter().enumerate() {
        let end = starts.get(pos + 1).copied().unwrap_or(lines.len());
        ranges.push((start, end));
    }
    Some((seq_indent, ranges))
}

fn parse_mapping_key_line(trimmed_left: &str) -> Option<(String, &str)> {
    let line = trimmed_left.trim_end_matches(['\r', '\n']);
    if line.is_empty() || line.starts_with('#') || line.starts_with('-') || line.starts_with('{') {
        return None;
    }
    let bytes = line.as_bytes();
    let (key, colon_idx) = if bytes[0] == b'"' || bytes[0] == b'\'' {
        let quote = bytes[0];
        let close = line[1..].find(quote as char)? + 1;
        let after = line[close + 1..].trim_start();
        if !after.starts_with(':') {
            return None;
        }
        let colon_offset = line.len() - after.len();
        (line[1..close].to_owned(), colon_offset)
    } else {
        let colon = line.find(':')?;
        let raw_key = line[..colon].trim();
        if raw_key.is_empty() || raw_key.contains(['[', ']', '{', '}', '#']) {
            return None;
        }
        (raw_key.to_owned(), colon)
    };
    let rest = &line[colon_idx + 1..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    Some((key, rest))
}

struct ItemKeySpan {
    key: String,
    start: usize,
    end: usize,
    on_dash_line: bool,
}

fn strip_item_subkeys(
    item_lines: &[&str],
    seq_indent: usize,
    subkeys: &BTreeSet<String>,
) -> Option<String> {
    let first = item_lines.first()?;
    let after_dash = &first[seq_indent + 1..];
    let after_dash_trimmed = after_dash.trim();
    if after_dash_trimmed.starts_with('{') {
        let joined: String = item_lines.concat();
        return strip_flow_mapping_in_text(&joined, seq_indent + 1, subkeys);
    }
    let (key_indent, spans) = if after_dash_trimmed.is_empty()
        || after_dash_trimmed.starts_with('#')
    {
        let first_key_idx = (1..item_lines.len()).find(|&i| !is_blank_or_comment(item_lines[i]))?;
        if item_lines[first_key_idx].trim_start().starts_with('{') {
            let joined: String = item_lines.concat();
            let offset: usize = item_lines[..first_key_idx].iter().map(|l| l.len()).sum();
            return strip_flow_mapping_in_text(&joined, offset, subkeys);
        }
        let k_ind = line_indent(item_lines[first_key_idx]);
        if k_ind <= seq_indent {
            return None;
        }
        let spans = scan_item_key_spans(item_lines, first_key_idx, k_ind, false)?;
        (k_ind, spans)
    } else {
        let spaces_after_dash = after_dash.bytes().take_while(|&b| b == b' ').count();
        let k_ind = seq_indent + 1 + spaces_after_dash;
        let spans = scan_item_key_spans(item_lines, 0, k_ind, true)?;
        (k_ind, spans)
    };

    let surviving: Vec<&ItemKeySpan> = spans.iter().filter(|s| !subkeys.contains(&s.key)).collect();
    if surviving.is_empty() {
        return None;
    }
    let first_removed_dash = spans
        .first()
        .is_some_and(|s| s.on_dash_line && subkeys.contains(&s.key));

    let mut out = String::new();
    if !spans[0].on_dash_line {
        for &pre in &item_lines[..spans[0].start] {
            out.push_str(pre);
        }
    }
    for (pos, sp) in surviving.iter().enumerate() {
        if pos == 0 && first_removed_dash {
            let line0 = item_lines[sp.start];
            let pad = key_indent.saturating_sub(seq_indent + 1).max(1);
            out.push_str(&" ".repeat(seq_indent));
            out.push('-');
            out.push_str(&" ".repeat(pad));
            out.push_str(line0.trim_start_matches(' '));
            for &cont in &item_lines[sp.start + 1..sp.end] {
                out.push_str(cont);
            }
        } else {
            for &line in &item_lines[sp.start..sp.end] {
                out.push_str(line);
            }
        }
    }
    let last_end = spans.last().map_or(item_lines.len(), |s| s.end);
    for &tail in &item_lines[last_end..] {
        out.push_str(tail);
    }
    Some(out)
}

fn scan_item_key_spans(
    item_lines: &[&str],
    start_idx: usize,
    key_indent: usize,
    first_on_dash_line: bool,
) -> Option<Vec<ItemKeySpan>> {
    let mut entries: Vec<(String, usize, bool)> = Vec::new();
    let mut block_scalar_indent: Option<usize> = None;

    for (i, &line) in item_lines.iter().enumerate().skip(start_idx) {
        if i == 0 && first_on_dash_line {
            let content = &line[key_indent..];
            let (key, val_part) = parse_mapping_key_line(content)?;
            entries.push((key, 0, true));
            if is_block_scalar_indicator(val_part) {
                block_scalar_indent = Some(key_indent);
            }
            continue;
        }
        if let Some(owner_indent) = block_scalar_indent {
            if line.trim().is_empty() || line_indent(line) > owner_indent {
                continue;
            }
            block_scalar_indent = None;
        }
        if is_blank_or_comment(line) {
            continue;
        }
        let ind = line_indent(line);
        if ind == key_indent {
            if let Some((key, val_part)) = parse_mapping_key_line(&line[key_indent..]) {
                entries.push((key, i, false));
                if is_block_scalar_indicator(val_part) {
                    block_scalar_indent = Some(key_indent);
                }
            }
        } else if ind < key_indent {
            return None;
        }
    }
    if entries.is_empty() {
        return None;
    }

    let mut spans = Vec::with_capacity(entries.len());
    for (pos, (key, start, on_dash_line)) in entries.iter().enumerate() {
        let mut end = entries
            .get(pos + 1)
            .map_or(item_lines.len(), |(_, next_start, _)| *next_start);
        // Keep trailing blank lines or comments at the end of the whole item attached outside the last key.
        if pos + 1 == entries.len() {
            while end > *start + 1 && is_blank_or_comment(item_lines[end - 1]) {
                end -= 1;
            }
        }
        spans.push(ItemKeySpan {
            key: key.clone(),
            start: *start,
            end,
            on_dash_line: *on_dash_line,
        });
    }
    Some(spans)
}
