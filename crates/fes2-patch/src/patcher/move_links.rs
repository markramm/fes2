//! Byte-span-preserving rewriter for wikilinks and relative Markdown links when an entry moves.
//!
//! Only the target span of each matching link changes; frontmatter, comments, anchors, aliases,
//! code spans, fenced/indented code blocks, HTML comments that start a line, and untouched prose stay byte-for-byte
//! identical.

use crate::markdown_embeds::WikilinkSpan;
use crate::markdown_file_links::{file_link_suffix_start, FileLinkSpan};
use crate::markdown_links::{unescape, MarkdownLinkRef};
use crate::markdown_scan::scan_body_link_spans;
use fes2_model::EntryId;

/// Describes an entry move within `moved_kb`.
#[derive(Clone, Copy)]
pub struct MoveLinkSpec<'a> {
    pub moved_kb: &'a str,
    pub old_id: &'a str,
    pub new_id: &'a str,
    pub old_rel_path: &'a str,
    pub new_rel_path: &'a str,
    /// Write `new_id` in place of a wikilink to the old path, because the new path would not
    /// resolve to the moved entry.
    pub link_by_id_only: bool,
    /// Whether a wikilink target in `moved_kb` resolves to the moved entry before the move.
    pub resolves_to_moved: &'a dyn Fn(&str) -> bool,
    /// Whether a path relative to the root of `moved_kb` exists.
    pub file_exists: &'a dyn Fn(&str) -> bool,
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

/// The path that `link_path`, written in the file `from_rel`, names relative to the KB root, with
/// `.` and `..` removed. A path outside the KB starts with `..`.
fn normalize_relative_path(from_rel: &str, link_path: &str) -> String {
    let from = from_rel.replace('\\', "/");
    let link = link_path.replace('\\', "/");
    let mut parts: Vec<&str> = from.split('/').collect();
    parts.pop();
    for seg in link.split('/') {
        match seg {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

/// Resolves a relative Markdown link `link_path` from `from_rel` to a normalized POSIX path
/// relative to the KB root, or `None` if it climbs out of the KB.
pub fn resolve_relative_markdown_path(from_rel: &str, link_path: &str) -> Option<String> {
    let path = normalize_relative_path(from_rel, link_path);
    (path != ".." && !path.starts_with("../")).then_some(path)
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

fn has_percent_escape(path: &str) -> bool {
    path.as_bytes()
        .windows(3)
        .any(|w| w[0] == b'%' && w[1].is_ascii_hexdigit() && w[2].is_ascii_hexdigit())
}

/// Percent-encodes what would end a link destination or change its meaning. Characters in `keep`
/// stay as they are.
fn encode_md_dest(path: &str, in_angles: bool, keep: &[char]) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            _ if keep.contains(&ch) => out.push(ch),
            '%' => out.push_str("%25"),
            '#' => out.push_str("%23"),
            '?' => out.push_str("%3F"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            ' ' if !in_angles => out.push_str("%20"),
            '\t' if !in_angles => out.push_str("%09"),
            '(' if !in_angles => out.push_str("%28"),
            ')' if !in_angles => out.push_str("%29"),
            _ => out.push(ch),
        }
    }
    out
}

fn parent_dir_posix(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// Whether a wikilink or frontmatter reference `target` (without its KB prefix) names the entry
/// with id `id` stored at `rel_path`: by id, by path, or by a last path segment that is the id.
/// This is what link resolution matches on; which entry wins when several match is for the index
/// to say.
pub fn link_target_names_entry(target: &str, id: &str, rel_path: &str) -> bool {
    let stem = strip_md_ext(target.trim());
    if stem.eq_ignore_ascii_case(id) || stem.eq_ignore_ascii_case(strip_md_ext(rel_path)) {
        return true;
    }
    stem.rsplit_once('/')
        .is_some_and(|(_, base)| base.eq_ignore_ascii_case(id) || EntryId::slugify(base) == id)
}

fn rewrite_wikilink_span(
    span: &WikilinkSpan,
    file_kb: &str,
    spec: &MoveLinkSpec<'_>,
) -> Option<String> {
    if span.kb.as_deref().unwrap_or(file_kb) != spec.moved_kb {
        return None;
    }
    let target = match span.kb {
        Some(_) => span.raw_target.split_once(':')?.1.trim(),
        None => span.raw_target.as_str(),
    };
    if !link_target_names_entry(target, spec.old_id, spec.old_rel_path)
        || !(spec.resolves_to_moved)(target)
    {
        return None;
    }

    let has_ext = has_md_extension(target);
    let stem = strip_md_ext(target);
    let id_changed = spec.old_id != spec.new_id;
    if !id_changed && stem.eq_ignore_ascii_case(spec.old_id) {
        return None;
    }
    let names_old_path = stem.eq_ignore_ascii_case(strip_md_ext(spec.old_rel_path));
    let new_target = if !has_ext && id_changed && stem.eq_ignore_ascii_case(spec.old_id) {
        spec.new_id
    } else if names_old_path && spec.old_rel_path != spec.new_rel_path {
        if spec.link_by_id_only {
            spec.new_id
        } else if has_ext {
            spec.new_rel_path
        } else {
            strip_md_ext(spec.new_rel_path)
        }
    } else if id_changed && !link_target_names_entry(target, spec.new_id, spec.new_rel_path) {
        spec.new_id
    } else {
        return None;
    };

    let replacement = match span.kb.as_deref() {
        Some(kb) => format!("{kb}:{new_target}"),
        None => new_target.to_owned(),
    };
    (replacement != span.raw_target).then_some(replacement)
}

/// The new destination, relative to `spec.new_rel_path`, of a link the moved file makes to
/// `link_path`. `None` when the link keeps working as it is.
fn own_link_after_move(link_path: &str, spec: &MoveLinkSpec<'_>) -> Option<String> {
    let target = normalize_relative_path(spec.old_rel_path, link_path);
    let to_itself = target == spec.old_rel_path;
    if !to_itself && parent_dir_posix(spec.old_rel_path) == parent_dir_posix(spec.new_rel_path) {
        return None;
    }
    let target_after = if to_itself {
        spec.new_rel_path
    } else {
        &target
    };
    Some(relative_markdown_path(spec.new_rel_path, target_after))
}

/// Replaces the path in the link destination `raw_dest`, which starts at byte `start` of `raw`
/// and is followed there by a `suffix_len`-byte query or fragment. `old_path` is the decoded old
/// path. A `?` written bare stays bare, and so does the `%` of an escape that is not UTF-8.
fn replace_destination_path(
    raw: &str,
    (start, end): (usize, usize),
    suffix_len: usize,
    old_path: &str,
    new_path: &str,
) -> Option<String> {
    let raw_dest = raw.get(start..end)?;
    let (raw_path, suffix) = raw_dest.split_at(raw_dest.len() - suffix_len);
    let mut keep = Vec::new();
    if raw_path.contains('?') {
        keep.push('?');
    }
    // Decoding gave up on these escapes because they are not UTF-8, so `old_path` has them too.
    if has_percent_escape(old_path) && unescape(raw_path) == old_path {
        keep.push('%');
    }
    let in_angles = start > 0 && raw.as_bytes().get(start - 1) == Some(&b'<');
    // A colon in the first segment would read as a URL scheme.
    let first_segment = new_path.split('/').next().unwrap_or(new_path);
    let here = if first_segment.contains(':') {
        "./"
    } else {
        ""
    };
    let path = encode_md_dest(new_path, in_angles, &keep);
    let replacement = format!("{here}{path}{suffix}");
    (replacement != raw_dest).then_some(replacement)
}

fn rewrite_markdown_link_span(
    raw: &str,
    link: &MarkdownLinkRef,
    file_rel_path: &str,
    is_moved_file: bool,
    spec: &MoveLinkSpec<'_>,
) -> Option<String> {
    let new_rel = if is_moved_file {
        own_link_after_move(&link.path, spec)?
    } else if resolve_relative_markdown_path(file_rel_path, &link.path)? == spec.old_rel_path {
        relative_markdown_path(file_rel_path, spec.new_rel_path)
    } else {
        return None;
    };
    let raw_dest = raw.get(link.target_byte_start..link.target_byte_end)?;
    let suffix_len = raw_dest.find('#').map_or(0, |pos| raw_dest.len() - pos);
    let span = (link.target_byte_start, link.target_byte_end);
    // Only the moved file's own links keep parts of the path they had.
    let old_path = if is_moved_file { &link.path } else { "" };
    replace_destination_path(raw, span, suffix_len, old_path, &new_rel)
}

/// Rewrites the moved file's link to an image or another file that is not an entry. A target
/// inside the KB must exist, because text such as `![x](img/a.png)` may be meant relative to some
/// other folder; a target outside the KB is never looked up.
fn rewrite_file_link_span(
    raw: &str,
    link: &FileLinkSpan,
    spec: &MoveLinkSpec<'_>,
) -> Option<String> {
    let mut new_rel = own_link_after_move(&link.path, spec)?;
    let target = normalize_relative_path(spec.old_rel_path, &link.path);
    let in_kb = target != ".." && !target.starts_with("../");
    if in_kb && !(spec.file_exists)(&target) {
        return None;
    }
    if new_rel.is_empty() {
        new_rel.push('.');
    }
    if link.path.ends_with('/') && !new_rel.ends_with('/') {
        new_rel.push('/');
    }
    let raw_dest = raw.get(link.target_byte_start..link.target_byte_end)?;
    let suffix_len = raw_dest.len() - file_link_suffix_start(raw_dest);
    let span = (link.target_byte_start, link.target_byte_end);
    replace_destination_path(raw, span, suffix_len, &link.path, &new_rel)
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
    let links = scan_body_link_spans(raw);
    let mut edits: Vec<(usize, usize, usize, String, String)> = Vec::new();

    for span in links.wikilinks {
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

    let mut push_destination = |start: usize, end: usize, line: usize, to: Option<String>| {
        if let Some(to) = to {
            edits.push((start, end, line, raw[start..end].to_owned(), to));
        }
    };
    if file_kb == spec.moved_kb {
        for link in &links.markdown_links {
            let to = rewrite_markdown_link_span(raw, link, file_rel_path, is_moved_file, spec);
            push_destination(link.target_byte_start, link.target_byte_end, link.line, to);
        }
    }
    if is_moved_file {
        for link in &links.file_links {
            let to = rewrite_file_link_span(raw, link, spec);
            push_destination(link.target_byte_start, link.target_byte_end, link.line, to);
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

    const ANY: MoveLinkSpec<'static> = MoveLinkSpec {
        moved_kb: "kb",
        old_id: "",
        new_id: "",
        old_rel_path: "",
        new_rel_path: "",
        link_by_id_only: false,
        resolves_to_moved: &|_| true,
        file_exists: &|_| true,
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
            ..ANY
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
            ..ANY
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
            ..ANY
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
            ..ANY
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

    #[test]
    fn rewrites_only_wikilinks_that_resolve_to_the_moved_entry() {
        let spec = MoveLinkSpec {
            old_id: "old",
            new_id: "arch/new",
            old_rel_path: "old.md",
            new_rel_path: "arch/new.md",
            resolves_to_moved: &|target| target != "OLD",
            ..ANY
        };
        let res = rewrite_links_for_moved_entry("[[old]] [[OLD]]\n", "kb", "a.md", false, &spec);
        assert_eq!(res.content, "[[arch/new]] [[OLD]]\n");
    }

    #[test]
    fn a_folder_link_keeps_its_slash_and_never_becomes_empty() {
        let spec = MoveLinkSpec {
            old_id: "notes/a",
            new_id: "a",
            old_rel_path: "notes/a.md",
            new_rel_path: "a.md",
            ..ANY
        };
        let raw = "[root](../) [bare](..) [img](img/) [out](../../x/)\n";
        let res = rewrite_links_for_moved_entry(raw, "kb", "notes/a.md", true, &spec);
        assert_eq!(
            res.content,
            "[root](./) [bare](.) [img](notes/img/) [out](../x/)\n"
        );
    }

    #[test]
    fn a_link_by_an_unchanged_id_is_left_alone_even_when_it_equals_the_old_path() {
        let spec = MoveLinkSpec {
            old_id: "foo",
            new_id: "foo",
            old_rel_path: "foo.md",
            new_rel_path: "arch/foo.md",
            ..ANY
        };
        let raw = "[[foo]] [[kb:foo|A]] [[foo.md]] [p](foo.md)\n";
        let res = rewrite_links_for_moved_entry(raw, "kb", "a.md", false, &spec);
        assert_eq!(
            res.content,
            "[[foo]] [[kb:foo|A]] [[foo.md]] [p](arch/foo.md)\n"
        );
    }

    #[test]
    fn own_links_keep_bare_queries_and_escapes_that_are_not_utf8() {
        let spec = MoveLinkSpec {
            old_id: "notes/o",
            new_id: "a/b/o",
            old_rel_path: "notes/o.md",
            new_rel_path: "a/b/o.md",
            ..ANY
        };
        let raw = "[a](../../x/caf%E9.png) [b](a.png?f=b.md) [c](50%.png) [d](a%3Fb%20c.png)\n";
        let res = rewrite_links_for_moved_entry(raw, "kb", "notes/o.md", true, &spec);
        assert_eq!(
            res.content,
            "[a](../../../x/caf%E9.png) [b](../../notes/a.png?f=b.md) [c](../../notes/50%25.png) [d](../../notes/a%3Fb%20c.png)\n"
        );
    }

    #[test]
    fn a_new_path_is_escaped_so_that_it_still_names_the_same_file() {
        let colon = MoveLinkSpec {
            old_id: "old",
            new_id: "re-x",
            old_rel_path: "old.md",
            new_rel_path: "Re: x.md",
            ..ANY
        };
        let res = rewrite_links_for_moved_entry("[x](old.md)\n", "kb", "c.md", false, &colon);
        assert_eq!(res.content, "[x](./Re:%20x.md)\n");

        let percent = MoveLinkSpec {
            old_id: "o",
            new_id: "o",
            old_rel_path: "a%20b/o.md",
            new_rel_path: "o.md",
            ..ANY
        };
        let raw = "[m](50%.md) [i](50%.png)\n";
        let res = rewrite_links_for_moved_entry(raw, "kb", "a%20b/o.md", true, &percent);
        assert_eq!(
            res.content,
            "[m](a%2520b/50%25.md) [i](a%2520b/50%25.png)\n"
        );
    }
}
