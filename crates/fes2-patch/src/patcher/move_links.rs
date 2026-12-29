//! Byte-span-preserving rewriter for wikilinks and relative Markdown links when an entry moves.
//!
//! Only the target span of each matching link changes; frontmatter, comments, anchors, aliases,
//! code spans, fenced/indented code blocks, HTML comments, and untouched prose stay byte-for-byte
//! identical.

use crate::markdown_embeds::WikilinkSpan;
use crate::markdown_links::MarkdownLinkRef;
use crate::markdown_scan::scan_body_link_spans;

/// Describes an entry move within `moved_kb`.
#[derive(Debug, Clone, Copy)]
pub struct MoveLinkSpec<'a> {
    pub moved_kb: &'a str,
    pub old_id: &'a str,
    pub new_id: &'a str,
    pub old_rel_path: &'a str,
    pub new_rel_path: &'a str,
}

/// One link target rewritten in a single file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkEdit {
    pub line: usize,
    pub from: String,
    pub to: String,
}

/// Result of rewriting links in one Markdown file for a moved entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewrittenLinks {
    pub content: String,
    pub changed: bool,
    pub rewrites: Vec<LinkEdit>,
}

/// Resolves a relative Markdown link `link_path` from `from_rel` to a normalized POSIX path
/// relative to the KB root, or `None` if it climbs out of the KB.
pub fn resolve_relative_markdown_path(from_rel: &str, link_path: &str) -> Option<String> {
    let normalized_from = from_rel.replace('\\', "/");
    let normalized_link = link_path.replace('\\', "/");
    let mut parts: Vec<&str> = normalized_from.split('/').collect();
    parts.pop();
    for seg in normalized_link.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// Computes the shortest POSIX relative path from the directory containing `from_rel` to `to_rel`.
pub fn relative_markdown_path(from_rel: &str, to_rel: &str) -> String {
    let from_norm = from_rel.replace('\\', "/");
    let to_norm = to_rel.replace('\\', "/");
    let mut from_dirs: Vec<&str> = from_norm.split('/').collect();
    from_dirs.pop();
    let to_parts: Vec<&str> = to_norm.split('/').collect();
    let to_dirs = &to_parts[..to_parts.len().saturating_sub(1)];

    let common = from_dirs
        .iter()
        .zip(to_dirs.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let mut out: Vec<&str> = vec![".."; from_dirs.len() - common];
    out.extend_from_slice(&to_parts[common..]);
    out.join("/")
}

fn has_md_extension(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown")
    })
}

fn strip_md_ext(path: &str) -> &str {
    if let Some((stem, ext)) = path.rsplit_once('.') {
        if !stem.is_empty() && matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown") {
            return stem;
        }
    }
    path
}

fn encode_bare_md_dest(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            ' ' => out.push_str("%20"),
            '\t' => out.push_str("%09"),
            '(' => out.push_str("%28"),
            ')' => out.push_str("%29"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(ch),
        }
    }
    out
}

fn encode_angle_md_dest(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            _ => out.push(ch),
        }
    }
    out
}

fn parent_dir_posix(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn rewrite_wikilink_span(
    span: &WikilinkSpan,
    file_kb: &str,
    spec: &MoveLinkSpec<'_>,
) -> Option<String> {
    let (kb_prefix, target_body) = match span.kb.as_deref() {
        Some(k) => {
            if k != spec.moved_kb {
                return None;
            }
            let body = span
                .raw_target
                .split_once(':')
                .map_or(span.raw_target.as_str(), |(_, rhs)| rhs.trim());
            (Some(k), body)
        }
        None => {
            if file_kb != spec.moved_kb {
                return None;
            }
            (None, span.raw_target.as_str())
        }
    };

    let has_ext = has_md_extension(target_body);
    let body_no_ext = strip_md_ext(target_body);
    let old_stem = strip_md_ext(spec.old_rel_path);
    let new_stem = strip_md_ext(spec.new_rel_path);

    let new_body = if has_ext && target_body.eq_ignore_ascii_case(spec.old_rel_path) {
        spec.new_rel_path
    } else if !has_ext
        && spec.old_id != spec.new_id
        && body_no_ext.eq_ignore_ascii_case(spec.old_id)
    {
        spec.new_id
    } else if spec.old_rel_path != spec.new_rel_path && body_no_ext.eq_ignore_ascii_case(old_stem) {
        if has_ext {
            spec.new_rel_path
        } else {
            new_stem
        }
    } else {
        return None;
    };

    let replacement = match kb_prefix {
        Some(k) => format!("{k}:{new_body}"),
        None => new_body.to_owned(),
    };
    (replacement != span.raw_target).then_some(replacement)
}

fn rewrite_markdown_link_span(
    raw: &str,
    link: &MarkdownLinkRef,
    file_rel_path: &str,
    is_moved_file: bool,
    spec: &MoveLinkSpec<'_>,
) -> Option<String> {
    let base_from = if is_moved_file {
        spec.old_rel_path
    } else {
        file_rel_path
    };
    let resolved = resolve_relative_markdown_path(base_from, &link.path)?;
    let new_rel = if is_moved_file {
        let same_dir = parent_dir_posix(spec.old_rel_path) == parent_dir_posix(spec.new_rel_path);
        if same_dir && resolved != spec.old_rel_path {
            return None;
        }
        let target_after = if resolved == spec.old_rel_path {
            spec.new_rel_path
        } else {
            resolved.as_str()
        };
        relative_markdown_path(spec.new_rel_path, target_after)
    } else if resolved == spec.old_rel_path {
        relative_markdown_path(file_rel_path, spec.new_rel_path)
    } else {
        return None;
    };

    let raw_dest = raw.get(link.target_byte_start..link.target_byte_end)?;
    let raw_anchor_suffix = raw_dest.find('#').map_or("", |pos| &raw_dest[pos..]);
    let in_angles =
        link.target_byte_start > 0 && raw.as_bytes().get(link.target_byte_start - 1) == Some(&b'<');
    let encoded_path = if in_angles {
        encode_angle_md_dest(&new_rel)
    } else {
        encode_bare_md_dest(&new_rel)
    };
    let replacement = format!("{encoded_path}{raw_anchor_suffix}");
    (replacement != raw_dest).then_some(replacement)
}

/// Rewrites every wikilink and relative Markdown link in `raw` affected by `spec`, preserving all
/// untouched bytes verbatim.
pub fn rewrite_links_for_moved_entry(
    raw: &str,
    file_kb: &str,
    file_rel_path: &str,
    is_moved_file: bool,
    spec: &MoveLinkSpec<'_>,
) -> RewrittenLinks {
    let (wikilinks, markdown_links) = scan_body_link_spans(raw);
    let mut edits: Vec<(usize, usize, usize, String, String)> = Vec::new();

    for span in wikilinks {
        if let Some(replacement) = rewrite_wikilink_span(&span, file_kb, spec) {
            edits.push((
                span.target_byte_start,
                span.target_byte_end,
                span.line,
                span.raw_target,
                replacement,
            ));
        }
    }

    if file_kb == spec.moved_kb {
        for link in markdown_links {
            if let Some(replacement) =
                rewrite_markdown_link_span(raw, &link, file_rel_path, is_moved_file, spec)
            {
                let from = raw[link.target_byte_start..link.target_byte_end].to_owned();
                edits.push((
                    link.target_byte_start,
                    link.target_byte_end,
                    link.line,
                    from,
                    replacement,
                ));
            }
        }
    }

    if edits.is_empty() {
        return RewrittenLinks {
            content: raw.to_owned(),
            changed: false,
            rewrites: Vec::new(),
        };
    }

    edits.sort_by_key(|(start, end, ..)| (*start, *end));
    let mut out = String::with_capacity(raw.len() + 64);
    let mut rewrites = Vec::with_capacity(edits.len());
    let mut cursor = 0usize;
    for (start, end, line, from, to) in edits {
        if start < cursor || end > raw.len() {
            continue;
        }
        out.push_str(&raw[cursor..start]);
        out.push_str(&to);
        cursor = end;
        rewrites.push(LinkEdit { line, from, to });
    }
    out.push_str(&raw[cursor..]);

    RewrittenLinks {
        content: out,
        changed: true,
        rewrites,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        relative_markdown_path, resolve_relative_markdown_path, rewrite_links_for_moved_entry,
        MoveLinkSpec,
    };

    #[test]
    fn computes_relative_paths_across_same_deeper_and_shallower_folders() {
        assert_eq!(relative_markdown_path("notes/a.md", "notes/b.md"), "b.md");
        assert_eq!(
            relative_markdown_path("notes/a.md", "archive/b.md"),
            "../archive/b.md"
        );
        assert_eq!(
            relative_markdown_path("a.md", "deep/sub/b.md"),
            "deep/sub/b.md"
        );
        assert_eq!(
            relative_markdown_path("deep/sub/a.md", "top.md"),
            "../../top.md"
        );
        assert_eq!(
            resolve_relative_markdown_path("notes/a.md", "../archive/b.md").as_deref(),
            Some("archive/b.md")
        );
        assert_eq!(resolve_relative_markdown_path("a.md", "../escape.md"), None);
    }

    #[test]
    fn rewrites_all_wikilink_and_markdown_link_forms_skipping_code() {
        let raw = "\
---
title: Caller
---
See [[old]], [[kb:old]], [[old#heading]], [[old^b1]], [[old|Alias]], [[kb:old#h|A]], ![[old]].
And [rel](../old.md), [anc](../old.md#sec), [ang](<../old.md#s>).
Code: `[[old]]` and `[x](../old.md)` stay.
```markdown
[[old]]
[x](../old.md)
```
";
        let spec = MoveLinkSpec {
            moved_kb: "kb",
            old_id: "old",
            new_id: "archive/new",
            old_rel_path: "old.md",
            new_rel_path: "archive/new.md",
        };
        let res = rewrite_links_for_moved_entry(raw, "kb", "sub/caller.md", false, &spec);
        assert!(res.changed);
        assert_eq!(res.rewrites.len(), 10);
        assert!(res.content.contains(
            "See [[archive/new]], [[kb:archive/new]], [[archive/new#heading]], [[archive/new^b1]], [[archive/new|Alias]], [[kb:archive/new#h|A]], ![[archive/new]]."
        ));
        assert!(res.content.contains(
            "And [rel](../archive/new.md), [anc](../archive/new.md#sec), [ang](<../archive/new.md#s>)."
        ));
        assert!(res
            .content
            .contains("Code: `[[old]]` and `[x](../old.md)` stay."));
        assert!(res
            .content
            .contains("```markdown\n[[old]]\n[x](../old.md)\n```"));
    }

    #[test]
    fn rewrites_moved_files_own_outgoing_relative_links_and_preserves_external() {
        let raw = "---\ntitle: Moved\n---\n[sib](peer.md#h) and [top](../top.md) and [self](moved.md#s) and [web](https://example.com/a.md).\n";
        let spec = MoveLinkSpec {
            moved_kb: "kb",
            old_id: "notes/moved",
            new_id: "deep/sub/moved",
            old_rel_path: "notes/moved.md",
            new_rel_path: "deep/sub/moved.md",
        };
        let res = rewrite_links_for_moved_entry(raw, "kb", "notes/moved.md", true, &spec);
        assert!(res.changed);
        assert!(res.content.contains(
            "[sib](../../notes/peer.md#h) and [top](../../top.md) and [self](moved.md#s) and [web](https://example.com/a.md)."
        ));
    }

    #[test]
    fn preserves_unchanged_links_on_same_folder_move_and_encodes_hash_and_percent() {
        let same_dir_raw = "---\ntitle: A\n---\n[p](./peer.md) and [s](./a.md#h).\n";
        let same_dir_spec = MoveLinkSpec {
            moved_kb: "kb",
            old_id: "notes/a",
            new_id: "notes/b",
            old_rel_path: "notes/a.md",
            new_rel_path: "notes/b.md",
        };
        let same =
            rewrite_links_for_moved_entry(same_dir_raw, "kb", "notes/a.md", true, &same_dir_spec);
        assert!(same.content.contains("[p](./peer.md) and [s](b.md#h)."));

        let special_raw = "---\ntitle: Caller\n---\n[h](old.md#sec) and [ang](<old.md#sec>).\n";
        let special_spec = MoveLinkSpec {
            moved_kb: "kb",
            old_id: "old",
            new_id: "c#/a%20b",
            old_rel_path: "old.md",
            new_rel_path: "c#/a%20b.md",
        };
        let special =
            rewrite_links_for_moved_entry(special_raw, "kb", "caller.md", false, &special_spec);
        assert!(
            special
                .content
                .contains("[h](c%23/a%2520b.md#sec) and [ang](<c%23/a%2520b.md#sec>)."),
            "{}",
            special.content
        );
    }
}
