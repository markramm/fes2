//! Appends to and removes items from a block-style YAML list in frontmatter by editing only the
//! affected item lines. Each edit is re-parsed and compared with the expected list; on any
//! mismatch the caller falls back to rewriting the whole field.

use crate::document::split_lines_with_offsets;
use crate::frontmatter_scan::{split_top_level_key_colon, YamlContinuationState};
use crate::yaml_emit::format_yaml_block_list_item;
use serde_json::Value;

/// Detects the indentation prefix (e.g. `""`, `"  "`, `"    "`) of a block-YAML sequence span,
/// returning `None` for flow lists (`key: [a, b]`) or non-sequence spans.
pub(crate) fn detect_block_list_indent(span_text: &str) -> Option<String> {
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
        if is_sequence_bullet(after_indent) {
            return Some(line[..indent_len].to_owned());
        }
        return None;
    }
    None
}

fn is_sequence_bullet(after_indent: &str) -> bool {
    after_indent == "-" || after_indent.starts_with("- ") || after_indent.starts_with("-\t")
}

/// Segments a block-YAML sequence span into `(byte_start, byte_end)` offsets within `span_text`
/// for each top-level sequence item at `indent`, keeping list-level comments (`<= indent.len()`)
/// outside item ranges while including item-nested fields, nested sequences, block scalars, and
/// item-indented comments (`> indent.len()`).
fn scan_block_list_item_spans(span_text: &str, indent: &str) -> Option<Vec<(usize, usize)>> {
    let indent_len = indent.len();
    let lines = split_lines_with_offsets(span_text);
    let mut items: Vec<(usize, usize)> = Vec::new();
    let mut current: Option<(usize, usize)> = None;
    let mut state = YamlContinuationState::default();

    for line in lines.iter().skip(1) {
        let trimmed = line.text.trim();
        if state.in_multiline_structure() {
            let was_in_quote = state.open_quote.is_some();
            state.scan_flow_and_quotes(line.text);
            if was_in_quote || (!trimmed.is_empty() && !trimmed.starts_with('#')) {
                if let Some((_, ref mut end)) = current {
                    *end = line.byte_end;
                }
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if line.text.starts_with('\t') {
            return None;
        }
        let line_indent = line.text.bytes().take_while(|&b| b == b' ').count();
        if let Some(bs_indent) = state.nested_bs_indent {
            if line_indent > bs_indent {
                if let Some((_, ref mut end)) = current {
                    *end = line.byte_end;
                }
                continue;
            }
            state.nested_bs_indent = None;
        }
        if trimmed.starts_with('#') {
            if line_indent > indent_len {
                if let Some((_, ref mut end)) = current {
                    *end = line.byte_end;
                }
            }
            continue;
        }
        if line_indent < indent_len {
            return None;
        }
        if line_indent == indent_len {
            let after_indent = &line.text[indent_len..];
            if !is_sequence_bullet(after_indent) {
                return None;
            }
            if let Some(done) = current.take() {
                items.push(done);
            }
            current = Some((line.byte_start, line.byte_end));
            state = YamlContinuationState::default();
            state.observe_nested_line(line.text);
        } else {
            let (_, ref mut end) = current.as_mut()?;
            *end = line.byte_end;
            state.observe_nested_line(line.text);
        }
    }

    if state.in_multiline_structure() {
        return None;
    }
    if let Some(done) = current {
        items.push(done);
    }
    Some(items)
}

fn compute_removed_item_indices(field: &str, items: &[Value], target: &Value) -> Vec<usize> {
    if items.contains(target) {
        return items
            .iter()
            .enumerate()
            .filter_map(|(idx, v)| (v == target).then_some(idx))
            .collect();
    }
    let Some(key) = target.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if !items.iter().any(Value::is_object) {
        return Vec::new();
    }
    let any_explicit_id = items
        .iter()
        .any(|item| fes2_model::extract_item_id(item).as_deref() == Some(key));
    items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let matched = if any_explicit_id {
                fes2_model::extract_item_id(item).as_deref() == Some(key)
            } else {
                fes2_model::extract_list_item_key(field, item).as_deref() == Some(key)
            };
            matched.then_some(idx)
        })
        .collect()
}

fn verify_single_list_field_yaml(snippet: &str, field: &str, expected: &[Value]) -> bool {
    let Ok(json_val) = fes2_model::yaml::parse_value(snippet) else {
        return false;
    };
    let Some(obj) = json_val.as_object() else {
        return false;
    };
    obj.len() == 1
        && obj
            .get(field)
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.as_slice() == expected)
}

/// Formats `value` as a block-sequence item at `span_text`'s detected indentation and verifies
/// that `span_text + insert` parses to `expected_items` (catching keep-chomp `|+`/`>+` trailing
/// blank lines that sit outside `span_text`, so the caller falls back safely to `apply_set`).
pub(crate) fn try_surgical_block_list_append(
    span_text: &str,
    field: &str,
    value: &Value,
    expected_items: &[Value],
    newline: &str,
) -> Option<String> {
    let indent = detect_block_list_indent(span_text)?;
    let insert = format_yaml_block_list_item(value, &indent, newline);
    let mut candidate = String::with_capacity(span_text.len() + insert.len());
    candidate.push_str(span_text);
    candidate.push_str(&insert);
    verify_single_list_field_yaml(&candidate, field, expected_items).then_some(insert)
}

/// Surgically excises matching list items (scalars or multi-line block-YAML objects matched by
/// exact value, `id`, or `source_ref`) from `span_text`, preserving untouched sibling items and
/// inline/interior YAML comments byte-for-byte. Verifies the edited field snippet parses to
/// `expected_filtered` before returning `Some(new_span_text)`.
pub(crate) fn try_surgical_block_list_remove(
    span_text: &str,
    field: &str,
    items: &[Value],
    target: &Value,
    expected_filtered: &[Value],
) -> Option<String> {
    let indent = detect_block_list_indent(span_text)?;
    let item_spans = scan_block_list_item_spans(span_text, &indent)?;
    if item_spans.len() != items.len() {
        return None;
    }
    let removed_indices = compute_removed_item_indices(field, items, target);
    if removed_indices.is_empty()
        || items.len().saturating_sub(removed_indices.len()) != expected_filtered.len()
    {
        return None;
    }

    let mut new_span = String::with_capacity(span_text.len());
    let mut cursor = 0usize;
    for idx in removed_indices {
        let (start, end) = *item_spans.get(idx)?;
        if start < cursor || end > span_text.len() {
            return None;
        }
        new_span.push_str(&span_text[cursor..start]);
        cursor = end;
    }
    new_span.push_str(&span_text[cursor..]);

    verify_single_list_field_yaml(&new_span, field, expected_filtered).then_some(new_span)
}
