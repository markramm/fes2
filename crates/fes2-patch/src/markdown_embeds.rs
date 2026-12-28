//! Finds `[[wikilinks]]` and `![[embeds]]` on one body line, skipping code spans and escaped
//! brackets, and tells embeds of asset files apart from embeds of other entries.

use crate::document::RawLine;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEmbedRef {
    pub raw_path: String,
    pub anchor: Option<String>,
    pub line: usize,
}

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

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct LineLinkScan {
    pub(crate) wikilinks: Vec<WikilinkSpan>,
    pub(crate) asset_embeds: Vec<AssetEmbedRef>,
}

const NON_MARKDOWN_ASSET_EXTS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "webp",
    "gif",
    "svg",
    "bmp",
    "ico",
    "tif",
    "tiff",
    "avif",
    "heic",
    "heif",
    "pdf",
    "mp4",
    "mov",
    "webm",
    "mkv",
    "avi",
    "mp3",
    "wav",
    "ogg",
    "m4a",
    "flac",
    "csv",
    "tsv",
    "json",
    "yaml",
    "yml",
    "toml",
    "xml",
    "html",
    "htm",
    "txt",
    "zip",
    "tar",
    "gz",
    "xlsx",
    "xls",
    "docx",
    "doc",
    "pptx",
    "ppt",
    "excalidraw",
    "drawio",
    "canvas",
    "psd",
    "ai",
    "fig",
    "eps",
];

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

fn is_preceded_by_unescaped_bang(bytes: &[u8], open_bracket_idx: usize) -> bool {
    if open_bracket_idx == 0 || bytes[open_bracket_idx - 1] != b'!' {
        return false;
    }
    let backslashes = bytes[..(open_bracket_idx - 1)]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count();
    backslashes % 2 == 0
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':'
}

fn is_markdown_extension(ext_lower: &str) -> bool {
    matches!(ext_lower, "md" | "markdown")
}

/// Returns true when a `!`-prefixed embed target (`![[target]]`) denotes a static non-Markdown
/// asset path rather than a Markdown entry transclusion (`![[entry-id]]` or `![[entry.md]]`).
pub(crate) fn is_non_markdown_asset_target(raw_target: &str) -> bool {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return false;
    }
    let normalized = trimmed.replace('\\', "/");
    let file_name = normalized.rsplit('/').next().unwrap_or(&normalized);
    if let Some((_, ext)) = file_name.rsplit_once('.') {
        let ext_lower = ext.to_ascii_lowercase();
        if is_markdown_extension(&ext_lower) {
            return false;
        }
        if NON_MARKDOWN_ASSET_EXTS.contains(&ext_lower.as_str()) {
            return true;
        }
    }
    let lower = normalized.to_ascii_lowercase();
    lower.starts_with("assets/")
        || lower.starts_with("./assets/")
        || normalized.starts_with('/')
        || normalized.starts_with("./")
        || normalized.starts_with("../")
        || normalized == ".."
        || normalized.contains("/../")
        || normalized.ends_with("/..")
        || trimmed.contains('\\')
        || has_windows_drive_prefix(trimmed)
}

fn split_inner_target_and_anchor(inner: &str) -> Option<(&str, Option<String>)> {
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
    if target_part.trim().is_empty() {
        return None;
    }
    Some((target_part, anchor))
}

fn parse_wikilink_span(
    inner: &str,
    inner_byte_start: usize,
    line_no: usize,
) -> Option<WikilinkSpan> {
    let (target_part, anchor) = split_inner_target_and_anchor(inner)?;
    let raw_target = target_part.trim();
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

fn parse_asset_embed_ref(inner: &str, line_no: usize) -> Option<AssetEmbedRef> {
    let (target_part, anchor) = split_inner_target_and_anchor(inner)?;
    let raw_path = target_part.trim();
    if !is_non_markdown_asset_target(raw_path) {
        return None;
    }
    Some(AssetEmbedRef {
        raw_path: raw_path.to_owned(),
        anchor,
        line: line_no,
    })
}

pub(crate) fn scan_line_links_and_embeds(line: &RawLine<'_>) -> LineLinkScan {
    let mut scan = LineLinkScan::default();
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
                    let is_embed = is_preceded_by_unescaped_bang(bytes, i);
                    if is_embed {
                        if let Some(embed) = parse_asset_embed_ref(inner, line.line_no) {
                            scan.asset_embeds.push(embed);
                            i = after_open_offset + close + 2;
                            continue;
                        }
                    }
                    if let Some(span) = parse_wikilink_span(
                        inner,
                        line.byte_start + after_open_offset,
                        line.line_no,
                    ) {
                        scan.wikilinks.push(span);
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
    scan
}

pub(crate) fn scan_line_wikilink_spans(line: &RawLine<'_>) -> Vec<WikilinkSpan> {
    scan_line_links_and_embeds(line).wikilinks
}

#[cfg(test)]
mod tests {
    use super::{is_non_markdown_asset_target, scan_line_links_and_embeds, AssetEmbedRef};
    use crate::document::RawLine;

    fn raw_line(text: &str) -> RawLine<'_> {
        RawLine {
            text,
            byte_start: 0,
            byte_end: text.len(),
            line_no: 7,
        }
    }

    #[test]
    fn classifies_non_markdown_assets_vs_markdown_transclusions() {
        for asset in [
            "assets/mockup.png",
            "diagram.SVG",
            "photos/shot.jpeg",
            "clip.mp4",
            "spec.pdf",
            "assets/no-ext-file",
            "./local.webp",
            "../outside.png",
            "../outside-no-ext",
            "/etc/passwd",
            "C:\\temp\\pic.png",
        ] {
            assert!(
                is_non_markdown_asset_target(asset),
                "expected '{asset}' to be classified as non-markdown asset"
            );
        }
        for entry in [
            "adr-0001",
            "my-note.md",
            "notes/sub-note.markdown",
            "other-kb:entry-1",
            "v1.2-release",
            "assets/overview.md",
        ] {
            assert!(
                !is_non_markdown_asset_target(entry),
                "expected '{entry}' to remain a markdown entry target"
            );
        }
    }

    #[test]
    fn separates_asset_embeds_from_entry_wikilinks_and_respects_code_and_escapes() {
        let line = raw_line(
            "See ![[assets/mockup.png|600]] and ![[docs/spec.pdf#page=2|Spec]] plus [[real-entry]] and `![[assets/in-code.png]]`.",
        );
        let res = scan_line_links_and_embeds(&line);
        assert_eq!(res.wikilinks.len(), 1);
        assert_eq!(res.wikilinks[0].target_id, "real-entry");
        assert_eq!(
            res.asset_embeds,
            vec![
                AssetEmbedRef {
                    raw_path: "assets/mockup.png".to_owned(),
                    anchor: None,
                    line: 7,
                },
                AssetEmbedRef {
                    raw_path: "docs/spec.pdf".to_owned(),
                    anchor: Some("#page=2".to_owned()),
                    line: 7,
                },
            ]
        );
    }

    #[test]
    fn markdown_transclusion_embeds_remain_entry_wikilinks() {
        let line = raw_line("Include ![[shared-note#summary]] and ![[other-kb:claim-1]].");
        let res = scan_line_links_and_embeds(&line);
        assert!(res.asset_embeds.is_empty());
        assert_eq!(res.wikilinks.len(), 2);
        assert_eq!(res.wikilinks[0].target_id, "shared-note");
        assert_eq!(res.wikilinks[0].anchor.as_deref(), Some("#summary"));
        assert_eq!(res.wikilinks[1].kb.as_deref(), Some("other-kb"));
        assert_eq!(res.wikilinks[1].target_id, "claim-1");
    }

    #[test]
    fn handles_escaped_bang_and_double_backslash_bang() {
        let escaped = raw_line(r"Literal \![[assets/not-embed.png]] and \\![[assets/real.png]]");
        let res = scan_line_links_and_embeds(&escaped);
        assert_eq!(res.wikilinks.len(), 1);
        assert_eq!(res.wikilinks[0].target_id, "assets/not-embed.png");
        assert_eq!(res.asset_embeds.len(), 1);
        assert_eq!(res.asset_embeds[0].raw_path, "assets/real.png");
    }
}
