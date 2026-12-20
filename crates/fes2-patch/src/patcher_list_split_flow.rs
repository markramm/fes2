//! Surgical flow-mapping and flow-sequence sub-key stripping (N2 + F8 + F7).
//!
//! Removes only declared split sub-keys from YAML flow-style sequence items
//! (`- {id: c1, value: 2935308.00, read: fetched}`) and flow sequences (`[{...}]`)
//! while preserving untouched key order, quoting, comments, and float representations verbatim.

use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn try_strip_flow_sequence_field(
    field_text: &str,
    field: &str,
    removals: &BTreeMap<usize, BTreeSet<String>>,
    expected_len: usize,
) -> Option<String> {
    let after_key = field_text.strip_prefix(field)?;
    let colon_rel = after_key.find(':')?;
    if !after_key[..colon_rel].trim().is_empty() {
        return None;
    }
    let val_start = field.len() + colon_rel + 1;
    let open_rel = field_text[val_start..].find('[')?;
    if !field_text[val_start..val_start + open_rel]
        .trim()
        .is_empty()
    {
        return None;
    }
    let open_idx = val_start + open_rel;
    let close_idx = find_matching_flow_delim(field_text, open_idx, b'[', b']')?;
    let elem_spans = split_flow_top_level_spans(&field_text[open_idx + 1..close_idx]);
    if elem_spans.len() != expected_len {
        return None;
    }
    let mut out = String::with_capacity(field_text.len());
    out.push_str(&field_text[..open_idx + 1]);
    let inner = &field_text[open_idx + 1..close_idx];
    let mut cursor = 0usize;
    for (idx, &(s, e)) in elem_spans.iter().enumerate() {
        out.push_str(&inner[cursor..s]);
        if let Some(subkeys) = removals.get(&idx).filter(|sk| !sk.is_empty()) {
            let edited = strip_flow_mapping_in_text(&inner[s..e], 0, subkeys)?;
            out.push_str(&edited);
        } else {
            out.push_str(&inner[s..e]);
        }
        cursor = e;
    }
    out.push_str(&inner[cursor..]);
    out.push_str(&field_text[close_idx..]);
    Some(out)
}

pub(crate) fn strip_flow_mapping_in_text(
    text: &str,
    search_from: usize,
    subkeys: &BTreeSet<String>,
) -> Option<String> {
    let open_rel = text[search_from..].find('{')?;
    if !text[search_from..search_from + open_rel].trim().is_empty() {
        return None;
    }
    let open_idx = search_from + open_rel;
    let close_idx = find_matching_flow_delim(text, open_idx, b'{', b'}')?;
    let tail = text[close_idx + 1..].trim();
    if !tail.is_empty() && !tail.starts_with('#') {
        return None;
    }
    let inner = &text[open_idx + 1..close_idx];
    let raw_spans = split_flow_top_level_spans(inner);
    if raw_spans.is_empty() {
        return None;
    }
    let mut kept: Vec<&str> = Vec::with_capacity(raw_spans.len());
    let mut removed_any = false;
    for &(s, e) in &raw_spans {
        let entry = inner[s..e].trim();
        if entry.is_empty() {
            continue;
        }
        let key = parse_flow_entry_key(entry)?;
        if subkeys.contains(&key) {
            removed_any = true;
        } else {
            kept.push(entry);
        }
    }
    if kept.is_empty() {
        return None;
    }
    if !removed_any {
        return Some(text.to_owned());
    }
    let lead_ws = &inner[..inner.len() - inner.trim_start().len()];
    let trail_ws = &inner[inner.trim_end().len()..];
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..open_idx + 1]);
    out.push_str(lead_ws);
    out.push_str(&kept.join(", "));
    out.push_str(trail_ws);
    out.push_str(&text[close_idx..]);
    Some(out)
}

fn find_matching_flow_delim(text: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    if bytes.get(open_idx).copied() != Some(open) {
        return None;
    }
    let mut depth = 0usize;
    let mut i = open_idx;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                i = advance_single_quoted(bytes, i)?;
                continue;
            }
            b'"' => {
                i = advance_double_quoted(bytes, i)?;
                continue;
            }
            b'#' if i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b if b == open => depth += 1,
            b if b == close => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_flow_top_level_spans(inner: &str) -> Vec<(usize, usize)> {
    let bytes = inner.as_bytes();
    let mut spans = Vec::new();
    let mut depth_brace = 0usize;
    let mut depth_bracket = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' => {
                let Some(next) = advance_single_quoted(bytes, i) else {
                    return Vec::new();
                };
                i = next;
                continue;
            }
            b'"' => {
                let Some(next) = advance_double_quoted(bytes, i) else {
                    return Vec::new();
                };
                i = next;
                continue;
            }
            b'#' if i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'\n' | b'\r') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => depth_brace += 1,
            b'}' => {
                let Some(next) = depth_brace.checked_sub(1) else {
                    return Vec::new();
                };
                depth_brace = next;
            }
            b'[' => depth_bracket += 1,
            b']' => {
                let Some(next) = depth_bracket.checked_sub(1) else {
                    return Vec::new();
                };
                depth_bracket = next;
            }
            b',' if depth_brace == 0 && depth_bracket == 0 => {
                spans.push((start, i));
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if depth_brace != 0 || depth_bracket != 0 {
        return Vec::new();
    }
    if !inner[start..].trim().is_empty() {
        spans.push((start, inner.len()));
    }
    spans
}

fn advance_single_quoted(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1).copied() == Some(b'\'') {
                i += 2;
                continue;
            }
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn advance_double_quoted(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

fn parse_flow_entry_key(entry: &str) -> Option<String> {
    let bytes = entry.as_bytes();
    let first = *bytes.first()?;
    if first == b'\'' {
        let end = advance_single_quoted(bytes, 0)?;
        if !entry[end..].trim_start().starts_with(':') {
            return None;
        }
        return Some(entry[1..end - 1].replace("''", "'"));
    }
    if first == b'"' {
        let end = advance_double_quoted(bytes, 0)?;
        if !entry[end..].trim_start().starts_with(':') {
            return None;
        }
        return serde_json::from_str::<String>(&entry[..end]).ok();
    }
    let colon = entry.find(':')?;
    let raw_key = entry[..colon].trim();
    if raw_key.is_empty() || raw_key.contains(['{', '}', '[', ']', ',']) {
        return None;
    }
    Some(raw_key.to_owned())
}

#[cfg(test)]
mod tests {
    use crate::try_surgical_strip_list_item_subkeys;
    use serde_json::json;
    use std::collections::{BTreeMap, BTreeSet};

    #[test]
    fn surgically_strips_flow_mapping_items_preserving_floats_order_and_quotes() {
        let raw = concat!(
            "---\n",
            "id: award-note\n",
            "title: Award Note\n",
            "type: note\n",
            "claims:\n",
            "  - {id: c1, type: figure, value: 2935308.00, read: fetched, outcome: verified} # keep comment\n",
            "  - {id: c2, value: 796000.00, quote: \"Award $796,000.00: \\\"exact\\\", {ok}\", tags: [a, b], read: unread}\n",
            "---\n\nBody.\n"
        );
        let mut removals = BTreeMap::new();
        removals.insert(0, BTreeSet::from(["read".to_owned(), "outcome".to_owned()]));
        removals.insert(1, BTreeSet::from(["read".to_owned()]));
        let expected_items = vec![
            json!({"id": "c1", "type": "figure", "value": 2935308.0}),
            json!({"id": "c2", "value": 796000.0, "quote": "Award $796,000.00: \"exact\", {ok}", "tags": ["a", "b"]}),
        ];
        let edited =
            try_surgical_strip_list_item_subkeys(raw, "claims", &removals, &expected_items)
                .expect("no error")
                .expect("surgical flow edit succeeded");
        assert!(edited.contains("  - {id: c1, type: figure, value: 2935308.00} # keep comment\n"));
        assert!(edited.contains(
            "  - {id: c2, value: 796000.00, quote: \"Award $796,000.00: \\\"exact\\\", {ok}\", tags: [a, b]}\n"
        ));
        assert!(!edited.contains("read:"));
        assert!(!edited.contains("outcome:"));
    }

    #[test]
    fn surgically_strips_inline_flow_sequence_field() {
        let raw = "---\nid: x\ntitle: X\ntype: note\nclaims: [{id: c1, value: 12.50, read: fetched}, {id: c2, outcome: verified}]\n---\n\nBody.\n";
        let mut removals = BTreeMap::new();
        removals.insert(0, BTreeSet::from(["read".to_owned()]));
        removals.insert(1, BTreeSet::from(["outcome".to_owned()]));
        let expected_items = vec![json!({"id": "c1", "value": 12.5}), json!({"id": "c2"})];
        let edited =
            try_surgical_strip_list_item_subkeys(raw, "claims", &removals, &expected_items)
                .expect("no error")
                .expect("surgical flow sequence edit succeeded");
        assert!(edited.contains("claims: [{id: c1, value: 12.50}, {id: c2}]\n"));
    }
}
