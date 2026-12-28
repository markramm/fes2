//! Shortens a rendered field description: a long `select[...]` option list or a large
//! `Object{...}` property tree collapses to a preview.

const COMPACT_SELECT_MAX_OPTIONS: usize = 8;
const COMPACT_OBJECT_MAX_FIELDS: usize = 4;
const COMPACT_INLINE_MAX_CHARS: usize = 120;
const COMPACT_PREVIEW_ITEMS: usize = 3;
const COMPACT_ITEM_MAX_CHARS: usize = 24;

fn truncate_preview(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}...")
}

fn find_matching_delim(s: &str, open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let (other_open, other_close) = if open == b'{' {
        (b'[', b']')
    } else {
        (b'{', b'}')
    };
    let mut depth = 0usize;
    let mut other_depth = 0usize;
    for (idx, &b) in s.as_bytes().iter().enumerate().skip(open_idx) {
        if other_depth > 0 {
            if b == other_open {
                other_depth += 1;
            } else if b == other_close {
                other_depth -= 1;
            }
            continue;
        }
        if b == other_open && depth > 0 {
            other_depth = 1;
        } else if b == open {
            depth += 1;
        } else if b == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(idx);
            }
        }
    }
    None
}

fn split_top_level_commas(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in inner.char_indices() {
        match ch {
            '{' => brace_depth += 1,
            '}' => brace_depth = brace_depth.saturating_sub(1),
            '[' => bracket_depth += 1,
            ']' => bracket_depth = bracket_depth.saturating_sub(1),
            ',' if brace_depth == 0 && bracket_depth == 0 => {
                let slice = inner[start..idx].trim();
                if !slice.is_empty() {
                    parts.push(slice);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn compact_options_inner(prefix: &str, inner: &str) -> Option<String> {
    let options: Vec<&str> = inner.split('|').collect();
    if options.len() <= COMPACT_SELECT_MAX_OPTIONS
        && inner.chars().count() <= COMPACT_INLINE_MAX_CHARS
    {
        return None;
    }
    let preview: Vec<String> = options
        .iter()
        .take(COMPACT_PREVIEW_ITEMS)
        .map(|o| truncate_preview(o, COMPACT_ITEM_MAX_CHARS))
        .collect();
    let suffix = if options.len() > COMPACT_PREVIEW_ITEMS {
        ", ..."
    } else {
        ""
    };
    Some(format!(
        "{prefix}[{} values: {}{suffix}]",
        options.len(),
        preview.join(", ")
    ))
}

fn compact_object_inner(inner: &str) -> Option<String> {
    let props = split_top_level_commas(inner);
    if props.len() <= COMPACT_OBJECT_MAX_FIELDS
        && inner.chars().count() <= COMPACT_INLINE_MAX_CHARS
        && !inner.contains("Object{")
    {
        return None;
    }
    let keys: Vec<String> = props
        .iter()
        .take(COMPACT_PREVIEW_ITEMS)
        .map(|p| {
            truncate_preview(
                p.split_once(':').map_or(*p, |(k, _)| k),
                COMPACT_ITEM_MAX_CHARS,
            )
        })
        .collect();
    let suffix = if props.len() > COMPACT_PREVIEW_ITEMS {
        ", ..."
    } else {
        ""
    };
    Some(format!(
        "object[{} fields: {}{suffix}]",
        props.len(),
        keys.join(", ")
    ))
}

/// Collapses oversized `select[...]` option lists and verbose `Object{...}` property trees
/// inside a rendered field descriptor, returning `(compacted, did_collapse)`.
pub(crate) fn compact_field_desc(desc: &str) -> (String, bool) {
    let mut out = String::with_capacity(desc.len().min(128));
    let mut collapsed = false;
    let mut i = 0usize;
    while i < desc.len() {
        let rest = &desc[i..];
        if rest.starts_with("select[") {
            let open_idx = i + "select".len();
            if let Some(close_idx) = find_matching_delim(desc, open_idx, b'[', b']') {
                let inner = &desc[(open_idx + 1)..close_idx];
                if let Some(short) = compact_options_inner("select", inner) {
                    out.push_str(&short);
                    collapsed = true;
                } else {
                    out.push_str(&desc[i..=close_idx]);
                }
                i = close_idx + 1;
                continue;
            }
        }
        if rest.starts_with("List[") {
            let open_idx = i + "List".len();
            if let Some(close_idx) = find_matching_delim(desc, open_idx, b'[', b']') {
                let inner = &desc[(open_idx + 1)..close_idx];
                if !inner.contains('[') && !inner.contains('{') && inner.contains('|') {
                    if let Some(short) = compact_options_inner("List", inner) {
                        out.push_str(&short);
                        collapsed = true;
                    } else {
                        out.push_str(&desc[i..=close_idx]);
                    }
                    i = close_idx + 1;
                    continue;
                }
            }
        }
        if rest.starts_with("Object{") {
            let open_idx = i + "Object".len();
            if let Some(close_idx) = find_matching_delim(desc, open_idx, b'{', b'}') {
                let inner = &desc[(open_idx + 1)..close_idx];
                if let Some(short) = compact_object_inner(inner) {
                    out.push_str(&short);
                    collapsed = true;
                } else {
                    let (sub, sub_col) = compact_field_desc(inner);
                    out.push_str("Object{");
                    out.push_str(&sub);
                    out.push('}');
                    collapsed |= sub_col;
                }
                i = close_idx + 1;
                continue;
            }
        }
        if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    (out, collapsed)
}

#[cfg(test)]
mod tests {
    use super::compact_field_desc;

    #[test]
    fn compacts_list_with_more_than_eight_options() {
        let desc = "List[a|b|c|d|e|f|g|h|i]";
        let (out, collapsed) = compact_field_desc(desc);
        assert!(collapsed);
        assert_eq!(out, "List[9 values: a, b, c, ...]");

        let short_desc = "List[a|b|c]";
        let (short_out, short_col) = compact_field_desc(short_desc);
        assert!(!short_col);
        assert_eq!(short_out, short_desc);

        // Nested List[Object{...}] is not misclassified as an option list.
        let nested = "List[Object{a: string, b: string}]";
        let (nested_out, nested_col) = compact_field_desc(nested);
        assert!(!nested_col);
        assert_eq!(nested_out, nested);
    }
}
