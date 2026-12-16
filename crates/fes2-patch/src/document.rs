use fes2_model::{EntryId, ErrorCode, FesError, SpanInfo};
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
    pub line: usize,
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
                start_line: b.line,
                end_line: b.line,
            });
        }
        out
    }
}

struct RawLine<'a> {
    text: &'a str,
    byte_start: usize,
    byte_end: usize,
    line_no: usize,
}

fn split_lines_with_offsets(raw: &str) -> Vec<RawLine<'_>> {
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

fn check_unsafe_yaml_constructs(fm_lines: &[RawLine<'_>]) -> Result<(), FesError> {
    for line in fm_lines {
        let trimmed = line.text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!(
                    "line {}: flow-style root frontmatter is refused to protect byte layout",
                    line.line_no
                ),
            ));
        }
        if trimmed.starts_with("<<:") {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!(
                    "line {}: YAML merge keys ('<<:') are not supported",
                    line.line_no
                ),
            ));
        }
        let unquoted = strip_quoted_segments(trimmed);
        for token in unquoted.split_whitespace() {
            if (token.starts_with('&') || token.starts_with('*')) && token.len() > 1 {
                return Err(FesError::new(
                    ErrorCode::UnsafeYamlConstruct,
                    format!(
                        "line {}: YAML anchors/aliases ('{token}') are refused to prevent silent alias corruption",
                        line.line_no
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn strip_quoted_segments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_single = false;
    let mut in_double = false;
    let mut prev_backslash = false;
    for ch in s.chars() {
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
            break;
        } else {
            out.push(ch);
        }
    }
    out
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
        let is_indented = line.text.starts_with(' ') || line.text.starts_with('\t');
        if is_indented {
            idx += 1;
            continue;
        }
        let Some((raw_key, after_colon)) = line.text.split_once(':') else {
            return Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "line {}: malformed top-level frontmatter line",
                    line.line_no
                ),
            ));
        };
        let key = raw_key.trim().to_owned();
        if !seen_keys.insert(key.clone()) {
            return Err(FesError::new(
                ErrorCode::UnsafeYamlConstruct,
                format!("line {}: duplicate frontmatter key '{key}'", line.line_no),
            ));
        }

        let inline_comment = extract_inline_comment(after_colon);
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
            if next_indented {
                if !next_trim.starts_with('#') {
                    last_value_end = next.byte_end;
                }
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

fn extract_inline_comment(after_colon: &str) -> Option<String> {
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
    yaml_rust2::YamlLoader::load_from_str(fm_slice).map_err(|err| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("YAML 1.2 syntax error in frontmatter: {err}"),
        )
    })?;
    let yaml_val: serde_yaml::Value = serde_yaml::from_str(fm_slice).map_err(|err| {
        FesError::new(
            ErrorCode::ValidationFailed,
            format!("frontmatter deserialization error: {err}"),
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
        _ => Err(FesError::new(
            ErrorCode::ValidationFailed,
            "frontmatter root must be a YAML mapping",
        )),
    }
}

fn scan_markdown_body(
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
    if raw_id.is_empty() {
        return None;
    }
    Some(WikilinkRef {
        kb,
        target_id: raw_id.to_owned(),
        anchor,
        line: line_no,
    })
}
