//! Scans frontmatter lines for the byte span of each top-level key and its value, without a
//! YAML parser, and refuses constructs a byte-level edit cannot preserve: a flow-style root,
//! merge keys, anchors and aliases.

use crate::document::{FrontmatterKeySpan, RawLine};
use fes2_model::{ErrorCode, FesError};
use std::collections::BTreeSet;

pub(crate) fn check_unsafe_yaml_constructs(fm_lines: &[RawLine<'_>]) -> Result<(), FesError> {
    let mut saw_first_content = false;
    for line in fm_lines {
        let trimmed = line.text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !saw_first_content {
            saw_first_content = true;
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                return Err(FesError::new(
                    ErrorCode::UnsafeYamlConstruct,
                    format!(
                        "line {}: flow-style root frontmatter is refused to protect byte layout",
                        line.line_no
                    ),
                ));
            }
        }
        let is_indented = line.text.starts_with(' ') || line.text.starts_with('\t');
        if !is_indented && trimmed.starts_with("<<:") {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!(
                    "line {}: YAML merge keys ('<<:') are not supported",
                    line.line_no
                ),
            ));
        }
        if let Some(bad_tok) = detect_yaml_node_anchor_or_alias(line.text) {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!(
                    "line {}: YAML anchors/aliases ('{bad_tok}') are refused to prevent silent alias corruption",
                    line.line_no
                ),
            ));
        }
    }
    Ok(())
}

fn detect_yaml_node_anchor_or_alias(line_text: &str) -> Option<&str> {
    let trimmed = line_text.trim_start();
    let candidate_rhs = if let Some(after_dash) = trimmed.strip_prefix("- ") {
        after_dash.trim_start()
    } else if !(line_text.starts_with(' ') || line_text.starts_with('\t')) {
        let (_, after_colon) = split_top_level_key_colon(line_text)?;
        after_colon.trim_start()
    } else {
        return None;
    };
    let first_tok = candidate_rhs.split_whitespace().next()?;
    if (first_tok.starts_with('&') || first_tok.starts_with('*'))
        && first_tok.len() > 1
        && first_tok[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some(first_tok)
    } else {
        None
    }
}

pub(crate) fn split_top_level_key_colon(line: &str) -> Option<(String, &str)> {
    if line.starts_with('"') {
        let mut escaped = false;
        for (idx, ch) in line.char_indices().skip(1) {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                let key_raw = &line[..=idx];
                let rest = line[(idx + 1)..].trim_start_matches([' ', '\t']);
                let after_colon = rest.strip_prefix(':')?;
                let parsed_key: String = fes2_model::yaml::from_str(key_raw).ok()?;
                return Some((parsed_key, after_colon));
            }
        }
        return None;
    }
    if line.starts_with('\'') {
        let bytes = line.as_bytes();
        let mut idx = 1usize;
        while idx < bytes.len() {
            if bytes[idx] == b'\'' {
                if bytes.get(idx + 1) == Some(&b'\'') {
                    idx += 2;
                    continue;
                }
                let inner = &line[1..idx];
                let rest = line[(idx + 1)..].trim_start_matches([' ', '\t']);
                let after_colon = rest.strip_prefix(':')?;
                return Some((inner.replace("''", "'"), after_colon));
            }
            idx += 1;
        }
        return None;
    }
    let sep_idx = find_unquoted_key_colon(line)?;
    let raw_key = &line[..sep_idx];
    let after_colon = &line[(sep_idx + 1)..];
    let trimmed_key = raw_key.trim();
    if trimmed_key.is_empty() || trimmed_key.starts_with('#') {
        return None;
    }
    Some((trimmed_key.to_owned(), after_colon))
}

fn find_unquoted_key_colon(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let next = bytes.get(idx + 1).copied();
            if matches!(next, None | Some(b' ' | b'\t')) {
                return Some(idx);
            }
        }
    }
    None
}

pub(crate) fn is_block_scalar_header(rhs: &str) -> bool {
    let trimmed = rhs.trim_start_matches([' ', '\t']);
    let Some(rest) = trimmed
        .strip_prefix('|')
        .or_else(|| trimmed.strip_prefix('>'))
    else {
        return false;
    };
    let bytes = rest.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && matches!(bytes[i], b'+' | b'-' | b'1'..=b'9') {
        i += 1;
    }
    let tail = rest[i..].trim_start_matches([' ', '\t']);
    tail.is_empty() || tail.starts_with('#')
}

#[derive(Debug, Default)]
pub(crate) struct YamlContinuationState {
    pub(crate) is_top_block_scalar: bool,
    pub(crate) nested_bs_indent: Option<usize>,
    pub(crate) flow_depth: usize,
    pub(crate) open_quote: Option<u8>,
}

impl YamlContinuationState {
    pub(crate) fn from_top_rhs(after_colon: &str) -> Self {
        let mut st = Self {
            is_top_block_scalar: is_block_scalar_header(after_colon),
            nested_bs_indent: None,
            flow_depth: 0,
            open_quote: None,
        };
        if !st.is_top_block_scalar {
            let trimmed = after_colon.trim_start_matches([' ', '\t']);
            if trimmed.starts_with(['[', '{', '"', '\'']) {
                st.scan_flow_and_quotes(trimmed);
            }
        }
        st
    }

    pub(crate) fn in_multiline_structure(&self) -> bool {
        self.flow_depth > 0 || self.open_quote.is_some()
    }

    pub(crate) fn observe_nested_line(&mut self, line_text: &str) {
        if let Some((base_indent, rhs)) = detect_nested_rhs(line_text) {
            if is_block_scalar_header(rhs) {
                self.nested_bs_indent = Some(base_indent);
            } else {
                let rhs_trim = rhs.trim_start_matches([' ', '\t']);
                if rhs_trim.starts_with(['[', '{', '"', '\'']) {
                    self.scan_flow_and_quotes(rhs_trim);
                }
            }
        }
    }

    pub(crate) fn scan_flow_and_quotes(&mut self, s: &str) {
        let bytes = s.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = self.open_quote {
                if q == b'"' {
                    if b == b'\\' {
                        i = (i + 2).min(bytes.len());
                        continue;
                    }
                    if b == b'"' {
                        self.open_quote = None;
                    }
                } else if b == b'\'' {
                    if bytes.get(i + 1) == Some(&b'\'') {
                        i += 2;
                        continue;
                    }
                    self.open_quote = None;
                }
                i += 1;
                continue;
            }
            if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
                break;
            }
            match b {
                b'[' | b'{' => self.flow_depth += 1,
                b']' | b'}' => self.flow_depth = self.flow_depth.saturating_sub(1),
                b'"' | b'\'' => {
                    let at_value_start =
                        i == 0 || matches!(bytes[i - 1], b' ' | b'\t' | b'[' | b'{' | b',' | b':');
                    if at_value_start {
                        self.open_quote = Some(b);
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
}

fn detect_nested_rhs(line_text: &str) -> Option<(usize, &str)> {
    let indent = line_text.bytes().take_while(|&b| b == b' ').count();
    let trimmed = &line_text[indent..];
    if let Some(after_dash) = trimmed.strip_prefix("- ") {
        let after_ws = after_dash.trim_start_matches([' ', '\t']);
        if let Some((_, rhs)) = split_top_level_key_colon(after_ws) {
            let key_col = indent + 2 + (after_dash.len() - after_ws.len());
            return Some((key_col, rhs));
        }
        return Some((indent, after_dash));
    }
    if trimmed == "-" {
        return None;
    }
    split_top_level_key_colon(trimmed).map(|(_, rhs)| (indent, rhs))
}

pub(crate) fn scan_frontmatter_key_spans(
    fm_lines: &[RawLine<'_>],
) -> Result<Vec<FrontmatterKeySpan>, FesError> {
    let mut spans: Vec<FrontmatterKeySpan> = Vec::new();
    let mut seen_keys = BTreeSet::new();
    let mut idx = 0usize;

    while idx < fm_lines.len() {
        let line = &fm_lines[idx];
        let trimmed = line.text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        let is_continuation = line.text.starts_with(' ')
            || line.text.starts_with('\t')
            || line.text.starts_with("- ")
            || trimmed == "-";
        if is_continuation {
            idx += 1;
            continue;
        }
        let Some((key, after_colon)) = split_top_level_key_colon(line.text) else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "line {}: malformed top-level frontmatter line",
                    line.line_no
                ),
            ));
        };
        if !seen_keys.insert(key.clone()) {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!("line {}: duplicate frontmatter key '{key}'", line.line_no),
            ));
        }

        let inline_comment = extract_inline_comment(after_colon);
        let (last_value_end, lookahead) =
            scan_key_value_extent(fm_lines, idx, line.byte_end, after_colon);

        spans.push(FrontmatterKeySpan {
            key,
            key_line_start: line.byte_start,
            value_end: last_value_end,
            inline_comment,
            line_number: line.line_no,
        });
        idx = lookahead;
    }
    Ok(spans)
}

fn scan_key_value_extent(
    fm_lines: &[RawLine<'_>],
    key_idx: usize,
    key_byte_end: usize,
    after_colon: &str,
) -> (usize, usize) {
    let mut state = YamlContinuationState::from_top_rhs(after_colon);
    let mut last_value_end = key_byte_end;
    let mut lookahead = key_idx + 1;

    while lookahead < fm_lines.len() {
        let next = &fm_lines[lookahead];
        let next_trim = next.text.trim();
        if state.in_multiline_structure() {
            let was_in_quote = state.open_quote.is_some();
            state.scan_flow_and_quotes(next.text);
            if was_in_quote || (!next_trim.is_empty() && !next_trim.starts_with('#')) {
                last_value_end = next.byte_end;
            }
            lookahead += 1;
            continue;
        }
        if next_trim.is_empty() {
            lookahead += 1;
            continue;
        }
        let next_indent = next.text.bytes().take_while(|&b| b == b' ').count();
        if let Some(bs_indent) = state.nested_bs_indent {
            if next_indent > bs_indent {
                last_value_end = next.byte_end;
                lookahead += 1;
                continue;
            }
            state.nested_bs_indent = None;
        }
        let next_indented = next.text.starts_with(' ') || next.text.starts_with('\t');
        if next_trim.starts_with('#') {
            if state.is_top_block_scalar && next_indented {
                last_value_end = next.byte_end;
            }
            lookahead += 1;
            continue;
        }
        let next_is_continuation = next_indented
            || next.text.starts_with("- ")
            || next_trim == "-"
            || split_top_level_key_colon(next.text).is_none();
        if next_is_continuation {
            last_value_end = next.byte_end;
            if !state.is_top_block_scalar {
                state.observe_nested_line(next.text);
            }
            lookahead += 1;
        } else {
            break;
        }
    }

    (last_value_end, lookahead)
}

pub(crate) fn extract_inline_comment(after_colon: &str) -> Option<String> {
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_backslash = false;
    let chars: Vec<(usize, char)> = after_colon.char_indices().collect();
    for (pos, &(byte_idx, ch)) in chars.iter().enumerate() {
        if in_double {
            if ch == '"' && !prev_backslash {
                in_double = false;
            }
            prev_backslash = ch == '\\' && !prev_backslash;
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else if ch == '"' {
            in_double = true;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '#' {
            let preceded_by_space = pos == 0
                || chars
                    .get(pos - 1)
                    .is_some_and(|(_, prev)| prev.is_ascii_whitespace());
            if preceded_by_space {
                let value_before = after_colon[..byte_idx].trim();
                if !value_before.is_empty()
                    && !value_before.starts_with('|')
                    && !value_before.starts_with('>')
                {
                    return Some(format!(" {}", after_colon[byte_idx..].trim_end()));
                }
            }
        }
    }
    None
}
