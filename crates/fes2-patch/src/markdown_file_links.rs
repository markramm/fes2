//! Finds the relative links on one body line that are not links to Markdown files: images, and
//! links to PDFs, folders and anything else. `markdown_links` finds the links to Markdown files.

use crate::document::RawLine;
use crate::markdown_links::{
    destination, has_scheme, is_escaped, is_markdown_path, label_end, percent_decode, unescape,
};

/// One relative link to a file that is not an entry, as written in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileLinkSpan {
    /// The target path relative to the linking file, percent-decoded, without `?query` or
    /// `#fragment`.
    pub(crate) path: String,
    pub(crate) line: usize,
    /// Byte range of the destination as written, counted from the start of the file.
    pub(crate) target_byte_start: usize,
    pub(crate) target_byte_end: usize,
}

pub(crate) fn scan_line_file_links(line: &RawLine<'_>) -> Vec<FileLinkSpan> {
    let mut out = Vec::new();
    scan_range(line, 0, line.text.len(), &mut out);
    out
}

/// Scans `from..to` of the line. A link's label is scanned too: `[![alt](a.png)](b.pdf)`.
fn scan_range(line: &RawLine<'_>, from: usize, to: usize, out: &mut Vec<FileLinkSpan>) {
    let text = line.text;
    let bytes = text.as_bytes();
    let mut i = from;
    while i < to {
        match bytes[i] {
            b'`' => {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                match text[i + run..].find(&text[i..i + run]) {
                    Some(close) => i += run + close + run,
                    None => i += run,
                }
            }
            b'[' if text[i..].starts_with("[[") => i += 2,
            b'[' if !is_escaped(bytes, i) => {
                let link = label_end(bytes, i)
                    .filter(|&close| bytes.get(close + 1) == Some(&b'('))
                    .and_then(|close| Some((close, destination(text, close + 2)?)));
                let Some((close, (start, end, link_end))) = link else {
                    i += 1;
                    continue;
                };
                scan_range(line, i + 1, close, out);
                let is_image = i > 0 && bytes[i - 1] == b'!' && !is_escaped(bytes, i - 1);
                out.extend(to_file_link(line, start, end, is_image));
                i = link_end + 1;
            }
            _ => i += 1,
        }
    }
}

fn to_file_link(
    line: &RawLine<'_>,
    start: usize,
    end: usize,
    is_image: bool,
) -> Option<FileLinkSpan> {
    let raw = &line.text[start..end];
    let raw_path = &raw[..file_link_suffix_start(raw)];
    if raw_path.is_empty() || raw_path.starts_with('/') || has_scheme(raw) {
        return None;
    }
    let is_markdown_link = {
        let before_fragment = raw.split('#').next().unwrap_or(raw);
        is_markdown_path(&percent_decode(&unescape(before_fragment)))
    };
    if is_markdown_link && !is_image {
        return None;
    }
    Some(FileLinkSpan {
        path: percent_decode(&unescape(raw_path)),
        line: line.line_no,
        target_byte_start: line.byte_start + start,
        target_byte_end: line.byte_start + end,
    })
}

/// Where the `?query` or `#fragment` of a destination starts, or its length if it has neither.
pub(crate) fn file_link_suffix_start(raw_dest: &str) -> usize {
    raw_dest.find(['?', '#']).unwrap_or(raw_dest.len())
}

#[cfg(test)]
mod tests {
    use super::scan_line_file_links;
    use crate::document::RawLine;

    fn found(text: &str) -> Vec<(String, String)> {
        scan_line_file_links(&RawLine {
            text,
            byte_start: 0,
            byte_end: text.len(),
            line_no: 1,
        })
        .into_iter()
        .map(|l| {
            let raw = &text[l.target_byte_start..l.target_byte_end];
            (l.path, raw.to_owned())
        })
        .collect()
    }

    fn pair(path: &str, raw: &str) -> (String, String) {
        (path.to_owned(), raw.to_owned())
    }

    #[test]
    fn finds_images_files_and_folders_with_query_and_fragment() {
        assert_eq!(
            found("ü ![a](../i/a%20b.png \"t\") [b](<x y.pdf#page=2>) [c](dir/) [d](e.svg?v=1)"),
            vec![
                pair("../i/a b.png", "../i/a%20b.png"),
                pair("x y.pdf", "x y.pdf#page=2"),
                pair("dir/", "dir/"),
                pair("e.svg", "e.svg?v=1"),
            ]
        );
    }

    #[test]
    fn finds_an_image_inside_the_label_of_a_link() {
        assert_eq!(
            found("[![a](a.png)](b.pdf) [![c](c.png)](note.md) ![n](note.md)"),
            vec![
                pair("a.png", "a.png"),
                pair("b.pdf", "b.pdf"),
                pair("c.png", "c.png"),
                pair("note.md", "note.md"),
            ]
        );
    }

    #[test]
    fn skips_markdown_links_urls_root_paths_anchors_code_and_escapes() {
        let line = "[m](a.md#h) [u](https://x.org/a.png) [r](/a.png) [h](#top) `![c](c.png)` \
                    \\[e](e.png) [[w]] [no](a b) [p](data:image/png;base64,AA)";
        assert_eq!(found(line), Vec::new());
    }
}
