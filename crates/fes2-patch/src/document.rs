//! Parses an entry's text into a `ParsedEntry`: frontmatter fields with the byte span of each
//! key, and the body's headings, blocks, wikilinks and embeds. Also computes the hashes of the
//! frontmatter and body layers and builds the entry outline.

use crate::frontmatter_scan::{check_unsafe_yaml_constructs, scan_frontmatter_key_spans};
use crate::markdown_embeds::AssetEmbedRef;
use crate::markdown_links::MarkdownLinkRef;
use crate::markdown_scan::scan_markdown_body;
use fes2_model::{EntryOutline, ErrorCode, FesError, OutlineBlockAnchor, OutlineHeading, SpanInfo};
#[cfg(test)]
use std::cell::Cell;
use std::collections::BTreeMap;

#[cfg(test)]
thread_local! {
    static THREAD_FM_YAML_PARSES: Cell<usize> = const { Cell::new(0) };
    static THREAD_BODY_SCANS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn record_fm_yaml_parse() {
    THREAD_FM_YAML_PARSES.with(|c| c.set(c.get().saturating_add(1)));
}

#[cfg(test)]
pub(crate) fn record_body_scan() {
    THREAD_BODY_SCANS.with(|c| c.set(c.get().saturating_add(1)));
}

#[cfg(test)]
pub(crate) fn thread_parse_counters() -> (usize, usize) {
    let fm = THREAD_FM_YAML_PARSES.with(Cell::get);
    let body = THREAD_BODY_SCANS.with(Cell::get);
    (fm, body)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterKeySpan {
    pub key: String,
    /// Byte offset of the `key:` line start within the full document.
    pub key_line_start: usize,
    /// Byte offset of the end of this key's value lines (including trailing newline, excluding standalone comments/blank lines after it).
    pub value_end: usize,
    /// The `# ...` comment on the key's own line, kept when the value is replaced.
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
    /// `true` when `fields["title"]` came from a heading or the id, not from the file.
    pub title_inferred: bool,
    pub headings: Vec<HeadingSpan>,
    pub blocks: Vec<BlockSpan>,
    pub wikilinks: Vec<WikilinkRef>,
    /// Relative links to other Markdown files: `[text](../other.md#heading)`.
    pub markdown_links: Vec<MarkdownLinkRef>,
    pub asset_embeds: Vec<AssetEmbedRef>,
}

impl ParsedEntry {
    pub fn frontmatter_raw_str(&self) -> &str {
        &self.raw[..self.body_byte_start]
    }

    /// The fields a read reports: `fields` without a title the file does not hold. Reads give
    /// the inferred title in their own top-level `title`.
    pub fn reported_fields(&self) -> BTreeMap<String, serde_json::Value> {
        let mut out = self.fields.clone();
        if self.title_inferred {
            out.remove("title");
        }
        out
    }

    pub fn body_str(&self) -> &str {
        &self.raw[self.body_byte_start..]
    }

    pub fn find_unique_block(&self, block_id: &str) -> Result<&BlockSpan, FesError> {
        find_unique_block_in_slice(&self.blocks, block_id, 0)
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

    /// Builds a compact outline of heading hierarchy and `^block-id` anchors matching `fes section` line spans.
    pub fn build_outline(&self) -> EntryOutline {
        build_outline_from_parts(
            &self.raw,
            &self.headings,
            &self.blocks,
            0,
            (self.body_lines.1, self.body_str().len()),
        )
    }
}

/// Builds an [`EntryOutline`] directly from indexed body text, shifting line spans by `body_start_line - 1`.
pub fn build_outline_from_body(
    body_text: &str,
    body_start_line: usize,
    total_lines: usize,
) -> EntryOutline {
    let lines = split_lines_with_offsets(body_text);
    let scanned = scan_markdown_body(&lines, body_text.len());
    let line_offset = body_start_line.saturating_sub(1);
    let computed_last = lines
        .last()
        .map_or(total_lines, |l| l.line_no + line_offset);
    build_outline_from_parts(
        body_text,
        &scanned.headings,
        &scanned.blocks,
        line_offset,
        (total_lines.max(computed_last), body_text.len()),
    )
}

fn build_outline_from_parts(
    raw: &str,
    headings: &[HeadingSpan],
    blocks: &[BlockSpan],
    line_offset: usize,
    (total_lines, total_bytes): (usize, usize),
) -> EntryOutline {
    let outline_headings = headings
        .iter()
        .map(|h| OutlineHeading {
            level: h.level,
            text: h.title.clone(),
            start_line: h.start_line + line_offset,
            end_line: h.end_line + line_offset,
            anchor: Some(h.slug.clone()),
        })
        .collect();
    let block_anchors = blocks
        .iter()
        .map(|b| {
            let raw_block = raw.get(b.byte_start..b.byte_end).unwrap_or("");
            let clean = crate::anchor::strip_trailing_block_marker(raw_block, &b.id);
            let normalized = crate::anchor::collapse_ascii_whitespace(clean);
            let preview = truncate_outline_preview(&normalized, 100);
            OutlineBlockAnchor {
                block_id: b.id.clone(),
                start_line: b.start_line + line_offset,
                end_line: b.end_line + line_offset,
                line: b.end_line + line_offset,
                preview,
            }
        })
        .collect();
    EntryOutline {
        headings: outline_headings,
        block_anchors,
        total_lines,
        total_bytes,
    }
}

fn truncate_outline_preview(text: &str, max_chars: usize) -> String {
    let mut out: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

pub(crate) fn find_unique_block_in_slice<'a>(
    blocks: &'a [BlockSpan],
    block_id: &str,
    line_offset: usize,
) -> Result<&'a BlockSpan, FesError> {
    let clean_id = block_id.trim_start_matches('^');
    let matches: Vec<&BlockSpan> = blocks.iter().filter(|b| b.id == clean_id).collect();
    match matches.as_slice() {
        [] => Err(FesError::new(
            ErrorCode::NotFound,
            format!("block '^{clean_id}' not found in entry"),
        )),
        [only] => Ok(*only),
        many => {
            let lines: Vec<String> = many
                .iter()
                .map(|b| {
                    let s = b.start_line + line_offset;
                    let e = b.end_line + line_offset;
                    if s == e {
                        format!("line {s}")
                    } else {
                        format!("lines {s}-{e}")
                    }
                })
                .collect();
            Err(FesError::new(
                ErrorCode::ValidationFailed,
                format!(
                    "ambiguous duplicate block id '^{clean_id}' appears at {}",
                    lines.join(", ")
                ),
            ))
        }
    }
}

pub(crate) struct RawLine<'a> {
    pub(crate) text: &'a str,
    pub(crate) byte_start: usize,
    pub(crate) byte_end: usize,
    pub(crate) line_no: usize,
}

pub(crate) fn split_lines_with_offsets(raw: &str) -> Vec<RawLine<'_>> {
    split_lines_with_offsets_at(raw, 0, 1)
}

pub(crate) fn split_lines_with_offsets_at(
    raw: &str,
    base_byte_offset: usize,
    start_line_no: usize,
) -> Vec<RawLine<'_>> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut line_no = start_line_no;
    for chunk in raw.split_inclusive('\n') {
        let end = offset + chunk.len();
        let trimmed = chunk.strip_suffix('\n').unwrap_or(chunk);
        let text = trimmed.strip_suffix('\r').unwrap_or(trimmed);
        out.push(RawLine {
            text,
            byte_start: base_byte_offset + offset,
            byte_end: base_byte_offset + end,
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
            byte_start: base_byte_offset + offset,
            byte_end: base_byte_offset + raw.len(),
            line_no,
        });
    }
    out
}

fn scan_frontmatter_lines(raw: &str) -> (Vec<RawLine<'_>>, Option<usize>) {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut close_idx = None;
    for (line_no, chunk) in (1usize..).zip(raw.split_inclusive('\n')) {
        let end = offset + chunk.len();
        let trimmed = chunk.strip_suffix('\n').unwrap_or(chunk);
        let text = trimmed.strip_suffix('\r').unwrap_or(trimmed);
        let idx = out.len();
        out.push(RawLine {
            text,
            byte_start: offset,
            byte_end: end,
            line_no,
        });
        offset = end;
        if idx >= 1 && text.trim_end() == "---" {
            close_idx = Some(idx);
            break;
        }
    }
    (out, close_idx)
}

/// Returns `(fm_hash_end, body_start)`:
/// - `fm_hash_end` ends immediately after the closing `---` delimiter line text (excluding its
///   trailing `\n`/`\r\n`), so adding or clearing a body on an EOF-`---` file never perturbs
///   `frontmatter_hash`.
/// - `body_start` is `lines[close_i].byte_end` (immediately after the closing delimiter's line
///   ending), matching `ParsedEntry::body_byte_start`.
pub(crate) fn frontmatter_layer_offsets(raw: &str) -> (usize, usize) {
    let has_bom = raw.starts_with('\u{feff}');
    let bom_len = if has_bom { '\u{feff}'.len_utf8() } else { 0 };
    let (lines, close_idx) = scan_frontmatter_lines(raw);
    let Some(first) = lines.first() else {
        return (0, 0);
    };
    let first_clean = if has_bom {
        &first.text[bom_len..]
    } else {
        first.text
    };
    if first_clean.trim_end() != "---" {
        return (bom_len, bom_len);
    }
    if let Some(close_i) = close_idx {
        let line = &lines[close_i];
        return (line.byte_start + line.text.len(), line.byte_end);
    }
    (bom_len, bom_len)
}

/// Computes `(frontmatter_hash, body_hash)` as `blake3:<hex>` over the raw frontmatter slice
/// up to the closing `---` token (excluding its trailing line ending) and the exact raw body
/// slice `&raw[body_start..]`.
pub fn compute_layer_hashes(raw: &str) -> (String, String) {
    let (fm_hash_end, body_start) = frontmatter_layer_offsets(raw);
    let fm_hash = crate::anchor::compute_blake3_hex(&raw.as_bytes()[..fm_hash_end]);
    let body_hash = crate::anchor::compute_blake3_hex(&raw.as_bytes()[body_start..]);
    (fm_hash, body_hash)
}

pub(crate) struct ParsedFrontmatter {
    pub(crate) has_bom: bool,
    pub(crate) newline: &'static str,
    pub(crate) fm_content_start: usize,
    pub(crate) fm_content_end: usize,
    pub(crate) body_byte_start: usize,
    pub(crate) close_line_no: usize,
    pub(crate) key_spans: Vec<FrontmatterKeySpan>,
    pub(crate) fields: BTreeMap<String, serde_json::Value>,
}

/// Parses and validates ONLY the YAML frontmatter envelope of `raw` without splitting or scanning
/// the Markdown body.
pub(crate) fn parse_frontmatter_only(raw: &str) -> Result<ParsedFrontmatter, FesError> {
    let has_bom = raw.starts_with('\u{feff}');
    let bom_len = if has_bom { '\u{feff}'.len_utf8() } else { 0 };
    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };

    let (lines, close_idx) = scan_frontmatter_lines(raw);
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
    let Some(close_i) = close_idx else {
        return Err(FesError::new(
            ErrorCode::ValidationFailed,
            "entry is missing closing '---' YAML frontmatter delimiter",
        ));
    };

    let fm_content_start = first.byte_end;
    let fm_content_end = lines[close_i].byte_start;
    let body_byte_start = lines[close_i].byte_end;
    let close_line_no = lines[close_i].line_no;
    let fm_slice = &raw[fm_content_start..fm_content_end];

    check_unsafe_yaml_constructs(&lines[1..close_i])?;
    let key_spans = scan_frontmatter_key_spans(&lines[1..close_i])?;
    let fields = parse_frontmatter_values(fm_slice)?;

    Ok(ParsedFrontmatter {
        has_bom,
        newline,
        fm_content_start,
        fm_content_end,
        body_byte_start,
        close_line_no,
        key_spans,
        fields,
    })
}

pub(crate) fn assemble_parsed_entry_from_frontmatter(
    raw: String,
    fm: ParsedFrontmatter,
) -> ParsedEntry {
    let body_slice = &raw[fm.body_byte_start..];
    let body_raw_lines =
        split_lines_with_offsets_at(body_slice, fm.body_byte_start, fm.close_line_no + 1);
    let total_lines = body_raw_lines
        .last()
        .map_or(fm.close_line_no, |l| l.line_no);
    let frontmatter_lines = (1, fm.close_line_no);
    let body_start_line = (fm.close_line_no + 1).min(total_lines.max(fm.close_line_no));
    let body_lines = (body_start_line, total_lines);
    let scanned = scan_markdown_body(&body_raw_lines, raw.len());

    ParsedEntry {
        raw,
        has_bom: fm.has_bom,
        newline: fm.newline,
        fm_content_start: fm.fm_content_start,
        fm_content_end: fm.fm_content_end,
        body_byte_start: fm.body_byte_start,
        frontmatter_lines,
        body_lines,
        key_spans: fm.key_spans,
        fields: fm.fields,
        title_inferred: false,
        headings: scanned.headings,
        blocks: scanned.blocks,
        wikilinks: scanned.wikilinks,
        markdown_links: scanned.markdown_links,
        asset_embeds: scanned.asset_embeds,
    }
}

pub fn parse_entry(raw: &str) -> Result<ParsedEntry, FesError> {
    let fm = parse_frontmatter_only(raw)?;
    Ok(assemble_parsed_entry_from_frontmatter(raw.to_owned(), fm))
}

/// Parses an entry with YAML frontmatter, or a plain Markdown file with none. Fills in a missing
/// `id` (from `fallback_id`), `type` (`note`) and `title` (first heading, else the id).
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
            parsed.title_inferred = true;
        }
        return Ok(parsed);
    }

    let newline = if raw.contains("\r\n") { "\r\n" } else { "\n" };
    let lines = split_lines_with_offsets(raw);
    let total_lines = lines.last().map_or(1, |l| l.line_no);
    let scanned = scan_markdown_body(&lines, raw.len());
    let title = scanned
        .headings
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
        title_inferred: true,
        headings: scanned.headings,
        blocks: scanned.blocks,
        wikilinks: scanned.wikilinks,
        markdown_links: scanned.markdown_links,
        asset_embeds: scanned.asset_embeds,
    })
}

pub(crate) fn parse_frontmatter_values(
    fm_slice: &str,
) -> Result<BTreeMap<String, serde_json::Value>, FesError> {
    #[cfg(test)]
    record_fm_yaml_parse();
    fes2_model::yaml12::parse_yaml12_frontmatter(fm_slice)
}
