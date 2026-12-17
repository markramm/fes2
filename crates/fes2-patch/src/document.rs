use crate::markdown_scan::scan_markdown_body;
use fes2_model::{ErrorCode, FesError, SpanInfo};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterKeySpan {
    pub key: String,
    /// Byte offset of the `key:` line start within the full document.
    pub key_line_start: usize,
    /// Byte offset of the end of this key's value lines (including trailing newline, excluding standalone comments/blank lines after it).
    pub value_end: usize,
    /// Optional inline `# ...` comment preserved on single-line scalar values.
    pub inline_comment: Option<String>,
    pub line_number: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingSpan {
    pub level: u8,
    pub title: String,
    pub slug: String,
    pub start_line: usize,
    pub end_line: usize,
    pub heading_byte_start: usize,
    pub content_byte_start: usize,
    pub subtree_byte_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockSpan {
    pub id: String,
    pub start_line: usize,
    pub end_line: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikilinkRef {
    pub kb: Option<String>,
    pub target_id: String,
    pub anchor: Option<String>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub struct ParsedEntry {
    pub raw: String,
    pub has_bom: bool,
    pub newline: &'static str,
    pub fm_content_start: usize,
    pub fm_content_end: usize,
    pub body_byte_start: usize,
    pub frontmatter_lines: (usize, usize),
    pub body_lines: (usize, usize),
    pub key_spans: Vec<FrontmatterKeySpan>,
    pub fields: BTreeMap<String, serde_json::Value>,
    pub headings: Vec<HeadingSpan>,
    pub blocks: Vec<BlockSpan>,
    pub wikilinks: Vec<WikilinkRef>,
}

impl ParsedEntry {
    pub fn body_str(&self) -> &str {
        &self.raw[self.body_byte_start..]
    }

    pub fn span_infos(&self) -> Vec<SpanInfo> {
        let mut out = Vec::with_capacity(self.headings.len() + self.blocks.len());
        for h in &self.headings {
            out.push(SpanInfo {
                kind: "heading".to_owned(),
                selector: h.slug.clone(),
                start_line: h.start_line,
                end_line: h.end_line,
            });
        }
        for b in &self.blocks {
            out.push(SpanInfo {
                kind: "block".to_owned(),
                selector: format!("^{}", b.id),
                start_line: b.start_line,
                end_line: b.end_line,
            });
        }
        out
    }
}

pub(crate) struct RawLine<'a> {
    pub(crate) text: &'a str,
    pub(crate) byte_start: usize,
    pub(crate) byte_end: usize,
    pub(crate) line_no: usize,
}

pub(crate) fn split_lines_with_offsets(raw: &str) -> Vec<RawLine<'_>> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut line_no = 1usize;
    for chunk in raw.split_inclusive('\n') {
        let end = offset + chunk.len();
        let trimmed = chunk.strip_suffix('\n').unwrap_or(chunk);
        let text = trimmed.strip_suffix('\r').unwrap_or(trimmed);
        out.push(RawLine {
            text,
            byte_start: offset,
            byte_end: end,
            line_no,
        });
        offset = end;
        line_no += 1;
    }
    if offset < raw.len() {
        let rest = &raw[offset..];
        let text = rest.strip_suffix('\r').unwrap_or(rest);
        out.push(RawLine {
            text,
            byte_start: offset,
            byte_end: raw.len(),
            line_no,
        });
    }
    out
}

pub fn parse_entry(raw: &str) -> Result<ParsedEntry, FesError> {
    let has_bom = raw.starts_with('\u{feff}');
    let bom_len = if has_bom { '\u{feff}'.len_utf8() } else { 0 };
    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };

    let lines = split_lines_with_offsets(raw);
    let Some(first) = lines.first() else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "entry is empty; expected YAML frontmatter delimited by '---'",
        ));
    };
    let first_clean = if has_bom {
        &first.text[bom_len..]
    } else {
        first.text
    };
    if first_clean.trim_end() != "---" {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "entry must begin with '---' YAML frontmatter delimiter",
        ));
    }

    let mut close_idx = None;
    for (idx, line) in lines.iter().enumerate().skip(1) {
        if line.text.trim_end() == "---" {
            close_idx = Some(idx);
            break;
        }
    }
    let Some(close_i) = close_idx else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "entry is missing closing '---' YAML frontmatter delimiter",
        ));
    };

    let fm_content_start = first.byte_end;
    let fm_content_end = lines[close_i].byte_start;
    let body_byte_start = lines[close_i].byte_end;
    let fm_slice = &raw[fm_content_start..fm_content_end];

    check_unsafe_yaml_constructs(&lines[1..close_i])?;
    let key_spans = scan_frontmatter_key_spans(&lines[1..close_i])?;
    let fields = parse_frontmatter_values(fm_slice)?;

    let total_lines = lines.last().map_or(close_i + 1, |l| l.line_no);
    let frontmatter_lines = (1, lines[close_i].line_no);
    let body_start_line = (lines[close_i].line_no + 1).min(total_lines.max(lines[close_i].line_no));
    let body_lines = (body_start_line, total_lines);

    let (headings, blocks, wikilinks) = scan_markdown_body(&lines[(close_i + 1)..], raw.len());

    Ok(ParsedEntry {
        raw: raw.to_owned(),
        has_bom,
        newline,
        fm_content_start,
        fm_content_end,
        body_byte_start,
        frontmatter_lines,
        body_lines,
        key_spans,
        fields,
        headings,
        blocks,
        wikilinks,
    })
}

/// Parses an entry with YAML frontmatter OR a Stage-0 plain Markdown file (inferring fallback `id`/`title`/`type`).
pub fn parse_entry_lenient(raw: &str, fallback_id: &str) -> Result<ParsedEntry, FesError> {
    let has_bom = raw.starts_with('\u{feff}');
    let bom_len = if has_bom { '\u{feff}'.len_utf8() } else { 0 };
    let after_bom = &raw[bom_len..];
    let has_frontmatter = after_bom.starts_with("---\n")
        || after_bom.starts_with("---\r\n")
        || after_bom.trim_end() == "---";

    if has_frontmatter {
        let mut parsed = parse_entry(raw)?;
        if !parsed.fields.contains_key("id") {
            parsed.fields.insert(
                "id".to_owned(),
                serde_json::Value::String(fallback_id.to_owned()),
            );
        }
        if !parsed.fields.contains_key("type") {
            parsed.fields.insert(
                "type".to_owned(),
                serde_json::Value::String("note".to_owned()),
            );
        }
        if !parsed.fields.contains_key("title") {
            let inferred_title = parsed
                .headings
                .first()
                .map_or_else(|| fallback_id.to_owned(), |h| h.title.clone());
            parsed.fields.insert(
                "title".to_owned(),
                serde_json::Value::String(inferred_title),
            );
        }
        return Ok(parsed);
    }

    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = split_lines_with_offsets(raw);
    let total_lines = lines.last().map_or(1, |l| l.line_no);
    let (headings, blocks, wikilinks) = scan_markdown_body(&lines, raw.len());
    let title = headings
        .first()
        .map_or_else(|| fallback_id.to_owned(), |h| h.title.clone());
    let mut fields = BTreeMap::new();
    fields.insert(
        "id".to_owned(),
        serde_json::Value::String(fallback_id.to_owned()),
    );
    fields.insert("title".to_owned(), serde_json::Value::String(title));
    fields.insert(
        "type".to_owned(),
        serde_json::Value::String("note".to_owned()),
    );

    Ok(ParsedEntry {
        raw: raw.to_owned(),
        has_bom,
        newline,
        fm_content_start: bom_len,
        fm_content_end: bom_len,
        body_byte_start: bom_len,
        frontmatter_lines: (0, 0),
        body_lines: (1, total_lines),
        key_spans: Vec::new(),
        fields,
        headings,
        blocks,
        wikilinks,
    })
}

fn check_unsafe_yaml_constructs(fm_lines: &[RawLine<'_>]) -> Result<(), FesError> {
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
                let parsed_key: String = serde_yaml::from_str(key_raw).ok()?;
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

fn is_block_scalar_header(after_colon: &str) -> bool {
    let trimmed = after_colon.trim_start();
    trimmed.starts_with('|') || trimmed.starts_with('>')
}

fn scan_frontmatter_key_spans(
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
        let is_block_scalar = is_block_scalar_header(after_colon);
        let mut last_value_end = line.byte_end;
        let mut lookahead = idx + 1;
        while lookahead < fm_lines.len() {
            let next = &fm_lines[lookahead];
            let next_trim = next.text.trim();
            if next_trim.is_empty() {
                lookahead += 1;
                continue;
            }
            let next_indented = next.text.starts_with(' ') || next.text.starts_with('\t');
            if next_trim.starts_with('#') {
                if is_block_scalar && next_indented {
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
                lookahead += 1;
            } else {
                break;
            }
        }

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

fn parse_frontmatter_values(
    fm_slice: &str,
) -> Result<BTreeMap<String, serde_json::Value>, FesError> {
    if fm_slice.trim().is_empty() {
        return Ok(BTreeMap::new());
    }
    let yaml_val: serde_yaml::Value = serde_yaml::from_str(fm_slice).map_err(|err| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("frontmatter YAML syntax error: {err}"),
        )
    })?;
    let json_val = serde_json::to_value(yaml_val).map_err(|err| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("frontmatter value conversion error: {err}"),
        )
    })?;
    match json_val {
        serde_json::Value::Null => Ok(BTreeMap::new()),
        serde_json::Value::Object(map) => Ok(map.into_iter().collect()),
        serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Array(_) => Err(FesError::new(
            ErrorCode::ValidationFailed,
            "frontmatter root must be a YAML mapping",
        )),
    }
}
