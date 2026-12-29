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

/// How deep to look for links inside link labels. `[![alt](a.png)](b.pdf)` needs one level.
const MAX_LABEL_DEPTH: usize = 4;

pub(crate) fn scan_line_file_links(line: &RawLine<'_>) -> Vec<FileLinkSpan> {
    let text = line.text;
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    // The labels around `i`: where each closes, and where scanning goes on after it.
    let mut labels: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if let Some((_, resume)) = labels.pop_if(|(close, _)| *close <= i) {
            i = i.max(resume);
            continue;
        }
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
                let Some(close) = label_end(bytes, i) else {
                    i += 1;
                    continue;
                };
                let mut resume = close + 1;
                if bytes.get(close + 1) == Some(&b'(') {
                    if let Some((start, end, link_end)) = destination(text, close + 2) {
                        let is_image = i > 0 && bytes[i - 1] == b'!' && !is_escaped(bytes, i - 1);
                        out.extend(to_file_link(line, start, end, is_image));
                        resume = link_end + 1;
                    }
                }
                if labels.len() < MAX_LABEL_DEPTH {
                    labels.push((close, resume));
                    i += 1;
                } else {
                    i = resume;
                }
            }
            _ => i += 1,
        }
    }
    out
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
                pair("b.pdf", "b.pdf"),
                pair("a.png", "a.png"),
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

    #[test]
    fn deeply_nested_labels_do_not_exhaust_the_stack() {
        let line = format!("{}{}", "[a".repeat(20_000), "](p.png)".repeat(20_000));
        assert!(!found(&line).is_empty());
    }
}
