//! Finds standard Markdown links to other Markdown files on one body line: `[text](other.md)`,
//! `[text](../dir/other.md#heading)` and `[text](<name with spaces.md>)`.
//!
//! Images, links with a scheme (`https:`, `mailto:`), links within the page (`#heading`),
//! root-relative paths (`/x.md`), and links to files that are not Markdown are left out. So are
//! links inside code spans and after an escaped bracket. Fenced and indented code are skipped by
//! the caller, which never passes those lines here.

use crate::document::RawLine;

/// One link to another Markdown file, as written in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownLinkRef {
    /// The target path relative to the linking file, percent-decoded, without the `#anchor`.
    pub path: String,
    /// The part after `#`, if any, without the `#`.
    pub anchor: Option<String>,
    /// 1-based line number in the file.
    pub line: usize,
    /// Byte range of the destination as written (inside the parentheses, without `<` `>`),
    /// counted from the start of the file.
    pub target_byte_start: usize,
    pub target_byte_end: usize,
}

pub(crate) fn is_escaped(bytes: &[u8], idx: usize) -> bool {
    bytes[..idx]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

/// Byte index of the `]` that closes the label opened at `open`, allowing nested brackets.
pub(crate) fn label_end(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'[' if !is_escaped(bytes, i) => depth += 1,
            b']' if !is_escaped(bytes, i) => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b'`' => {
                // A code span inside the label, such as [`file.md`](file.md): skip over it.
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                let fence = &bytes[i..i + run];
                if let Some(close) = bytes[i + run..].windows(run).position(|w| w == fence) {
                    i += run + close + run;
                    continue;
                }
                i += run;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// The destination that starts right after `(` at `start`: its byte range, and where the link
/// ends. Follows CommonMark: `<...>` may hold spaces; a bare destination ends at whitespace or at
/// the `)` that balances it, and may be followed by a title.
pub(crate) fn destination(text: &str, start: usize) -> Option<(usize, usize, usize)> {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    if bytes.get(i) == Some(&b'<') {
        let close = text[i + 1..].find('>')? + i + 1;
        if text[i + 1..close].contains('<') || text[i + 1..close].contains('\n') {
            return None;
        }
        return Some((i + 1, close, after_destination(text, close + 1)?));
    }
    let dest_start = i;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' if !is_escaped(bytes, i) => depth += 1,
            b')' if !is_escaped(bytes, i) => {
                if depth == 0 {
                    return Some((dest_start, i, i));
                }
                depth -= 1;
            }
            b' ' | b'\t' => return Some((dest_start, i, after_destination(text, i)?)),
            _ => {}
        }
        i += 1;
    }
    None
}

pub(crate) fn has_scheme(dest: &str) -> bool {
    let Some((scheme, _)) = dest.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// The index of the `)` that closes a link whose destination ends at `start`: optional spaces,
/// an optional `"title"`, `'title'` or `(title)`, optional spaces, then `)`. `None` if anything
/// else follows, because then it is not a link.
fn after_destination(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let skip_spaces = |mut i: usize| {
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        i
    };
    let mut i = skip_spaces(start);
    let closer = match bytes.get(i)? {
        b')' => return Some(i),
        b'"' => b'"',
        b'\'' => b'\'',
        b'(' => b')',
        _ => return None,
    };
    i += 1;
    while bytes.get(i)? != &closer || is_escaped(bytes, i) {
        i += 1;
    }
    i = skip_spaces(i + 1);
    (bytes.get(i)? == &b')').then_some(i)
}

/// Removes CommonMark backslash escapes: `\)` is `)`, for any ASCII punctuation.
pub(crate) fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek().is_some_and(|n| n.is_ascii_punctuation()) {
            continue;
        }
        out.push(c);
    }
    out
}

pub(crate) fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let (hi, lo) = (bytes[i + 1], bytes[i + 2]);
            if hi.is_ascii_hexdigit() && lo.is_ascii_hexdigit() {
                let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hex(hi) * 16 + hex(lo));
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| raw.to_owned())
}

pub(crate) fn is_markdown_path(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown")
    })
}

fn to_link_ref(
    raw_dest: &str,
    line: &RawLine<'_>,
    start: usize,
    end: usize,
) -> Option<MarkdownLinkRef> {
    if raw_dest.is_empty()
        || raw_dest.starts_with('#')
        || raw_dest.starts_with('/')
        || has_scheme(raw_dest)
    {
        return None;
    }
    let (raw_path, anchor) = match raw_dest.split_once('#') {
        Some((p, a)) => (
            p,
            Some(percent_decode(&unescape(a))).filter(|a| !a.is_empty()),
        ),
        None => (raw_dest, None),
    };
    let path = percent_decode(&unescape(raw_path));
    if !is_markdown_path(&path) {
        return None;
    }
    Some(MarkdownLinkRef {
        path,
        anchor,
        line: line.line_no,
        target_byte_start: line.byte_start + start,
        target_byte_end: line.byte_start + end,
    })
}

pub(crate) fn scan_line_markdown_links(line: &RawLine<'_>) -> Vec<MarkdownLinkRef> {
    let text = line.text;
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'`' => {
                let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
                let fence = &text[i..i + run];
                match text[i + run..].find(fence) {
                    Some(close) => i += run + close + run,
                    None => i += run,
                }
            }
            b'[' if text[i..].starts_with("[[") => i += 2,
            b'[' if is_escaped(bytes, i)
                || (i > 0 && bytes[i - 1] == b'!' && !is_escaped(bytes, i - 1)) =>
            {
                i += 1;
            }
            b'[' => {
                let Some(close) = label_end(bytes, i) else {
                    i += 1;
                    continue;
                };
                if bytes.get(close + 1) != Some(&b'(') {
                    i = close + 1;
                    continue;
                }
                match destination(text, close + 2) {
                    Some((start, end, link_end)) => {
                        out.extend(to_link_ref(&text[start..end], line, start, end));
                        i = link_end + 1;
                    }
                    None => i = close + 1,
                }
            }
            _ => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{scan_line_markdown_links, MarkdownLinkRef};
    use crate::document::RawLine;

    fn links(text: &str) -> Vec<MarkdownLinkRef> {
        scan_line_markdown_links(&RawLine {
            text,
            byte_start: 100,
            byte_end: 100 + text.len(),
            line_no: 7,
        })
    }

    fn paths(text: &str) -> Vec<(String, Option<String>)> {
        links(text)
            .into_iter()
            .map(|l| (l.path, l.anchor))
            .collect()
    }

    #[test]
    fn finds_relative_markdown_links_with_anchors() {
        assert_eq!(
            paths("See [runbook](runbook.md) and [x](../ops/deploy.md#rollback-steps)."),
            vec![
                ("runbook.md".to_owned(), None),
                (
                    "../ops/deploy.md".to_owned(),
                    Some("rollback-steps".to_owned())
                ),
            ]
        );
    }

    #[test]
    fn records_the_destination_span_for_rewriting() {
        let found = links("a [b](dir/c.md) d");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].line, 7);
        assert_eq!(
            (found[0].target_byte_start, found[0].target_byte_end),
            (106, 114)
        );
    }

    #[test]
    fn decodes_percent_escapes_and_angle_brackets() {
        assert_eq!(
            paths("[a](My%20Note.md) [b](<Other Note.md>) [c](<d.md> \"title\")"),
            vec![
                ("My Note.md".to_owned(), None),
                ("Other Note.md".to_owned(), None),
                ("d.md".to_owned(), None),
            ]
        );
    }

    #[test]
    fn accepts_titles_and_balanced_parentheses() {
        assert_eq!(
            paths("[a](notes/x.md \"The X\") [b](notes/y_(draft).md)"),
            vec![
                ("notes/x.md".to_owned(), None),
                ("notes/y_(draft).md".to_owned(), None),
            ]
        );
    }

    #[test]
    fn skips_images_urls_page_anchors_root_paths_and_other_files() {
        let line = "![img](pic.md) [u](https://x.org/a.md) [m](mailto:a@b.md) [h](#top) \
                    [r](/abs/x.md) [p](paper.pdf) [d](dir/) [n](.md)";
        assert_eq!(paths(line), Vec::new());
    }

    #[test]
    fn skips_code_spans_wikilinks_and_escaped_brackets() {
        let line = "`[a](a.md)` ``[b](b.md)`` [[c.md]] \\[d](d.md) [e](e.md)";
        assert_eq!(paths(line), vec![("e.md".to_owned(), None)]);
    }

    #[test]
    fn handles_nested_brackets_in_labels_and_unicode() {
        assert_eq!(
            paths("[see [this] one](näher/ü.md) — [ok](ok.markdown)"),
            vec![
                ("näher/ü.md".to_owned(), None),
                ("ok.markdown".to_owned(), None)
            ]
        );
    }

    #[test]
    fn unescapes_backslashes_and_requires_a_real_title() {
        assert_eq!(paths(r"[e](b\).md)"), vec![("b).md".to_owned(), None)]);
        assert_eq!(
            paths(r#"[t](a.md "Title") [u](<b c.md> 'x') [v](d.md (y))"#),
            vec![
                ("a.md".to_owned(), None),
                ("b c.md".to_owned(), None),
                ("d.md".to_owned(), None)
            ]
        );
        assert!(paths("[t](zz.md and more)").is_empty());
    }

    #[test]
    fn allows_code_spans_inside_the_label() {
        assert_eq!(
            paths("See [`docs/json-contracts.md`](json-contracts.md) and [`a]`](b.md)."),
            vec![
                ("json-contracts.md".to_owned(), None),
                ("b.md".to_owned(), None)
            ]
        );
    }

    #[test]
    fn ignores_unterminated_links() {
        assert_eq!(paths("[a](b.md and more"), Vec::new());
        assert_eq!(paths("[a] (b.md)"), Vec::new());
    }
}
