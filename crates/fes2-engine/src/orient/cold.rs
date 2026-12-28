//! `fes orient --cold-copy`: reduces the focal entry to its subtitle and body text.
//!
//! Ids, paths, hashes, other fields and meta records are cleared. HTML comments and the sections
//! named by `kb.yaml` or `--strip-section` are removed from the body.

use crate::library::KbHandle;
use fes2_model::schema::{parse_cold_copy_strip_sections_yaml, DEFAULT_COLD_COPY_STRIP_SECTIONS};
use fes2_model::{
    EntryId, EntryProjection, EpistemicState, EpistemicSummary, ErrorCode, FesError, OrientRequest,
};
use serde_json::Value;

pub(crate) fn validate_cold_copy_args(req: &OrientRequest) -> Result<(), FesError> {
    if !req.strip_sections.is_empty() && !req.cold_copy {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --strip-section requires --cold-copy",
        ));
    }
    if req.strip_sections.iter().any(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::InvalidArgument,
            "orient --strip-section heading cannot be empty",
        ));
    }
    Ok(())
}

pub(crate) fn resolve_cold_copy_strip_sections(
    handle: Option<&KbHandle>,
    extra_sections: &[String],
) -> Vec<String> {
    let mut sections = handle
        .and_then(|h| std::fs::read_to_string(h.root_dir().join("kb.yaml")).ok())
        .and_then(|raw| parse_cold_copy_strip_sections_yaml(&raw).ok().flatten())
        .unwrap_or_else(|| {
            DEFAULT_COLD_COPY_STRIP_SECTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        });
    for extra in extra_sections {
        let trimmed = extra.trim();
        if !trimmed.is_empty() && !sections.iter().any(|s| s.eq_ignore_ascii_case(trimmed)) {
            sections.push(trimmed.to_owned());
        }
    }
    sections
}

pub(crate) fn strip_for_cold_copy(
    focal: &mut EntryProjection,
    handle: Option<&KbHandle>,
    extra_sections: &[String],
) {
    let subtitle = focal
        .fields
        .get("subtitle")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(|s| Value::String(s.to_owned()));
    focal.fields.clear();
    if let Some(sub) = subtitle {
        focal.fields.insert("subtitle".to_owned(), sub);
    }
    focal.meta_tail.clear();
    focal.meta_tail_omitted.clear();
    focal.omitted.clear();
    focal.spans.clear();
    focal.entry_ref.clear();
    focal.kb.clear();
    focal.id.clear();
    focal.path.clear();
    focal.content_hash.clear();
    focal.frontmatter_hash.clear();
    focal.body_hash.clear();
    focal.frontmatter_lines = (0, 0);
    focal.body_lines = (0, 0);
    focal.epistemic = EpistemicSummary {
        state: EpistemicState::Unverified,
        verified_anchors: 0,
        stale_anchors: 0,
        negative_sweeps: 0,
        open_challenges: 0,
        supported_by: Vec::new(),
        contradicted_by: Vec::new(),
        compromised_premises: Vec::new(),
    };
    let strip_sections = resolve_cold_copy_strip_sections(handle, extra_sections);
    focal.body = scrub_cold_copy_body(&focal.body, &strip_sections);
}

pub(crate) fn redact_cold_copy_lease(
    lease: Option<fes2_model::LeaseRecord>,
) -> Option<fes2_model::LeaseRecord> {
    lease.map(|mut l| {
        l.kb.clear();
        l.id.clear();
        l
    })
}

pub(crate) fn scrub_cold_copy_body(body: &str, strip_sections: &[String]) -> String {
    let without_comments = strip_html_comments(body);
    let without_sections = strip_appendix_sections(&without_comments, strip_sections);
    collapse_blank_lines(&without_sections)
}

#[derive(Clone, Copy)]
struct FenceState {
    ch: char,
    len: usize,
}

fn parse_fence_open(line: &str) -> Option<FenceState> {
    let trimmed = trim_up_to_three_spaces(line);
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    if first == '`' && trimmed[count..].contains('`') {
        return None;
    }
    Some(FenceState {
        ch: first,
        len: count,
    })
}

fn is_fence_close(line: &str, open: FenceState) -> bool {
    let trimmed = trim_up_to_three_spaces(line);
    let count = trimmed.chars().take_while(|&c| c == open.ch).count();
    count >= open.len && trimmed[count..].trim().is_empty()
}

fn trim_up_to_three_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < 3 && i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    &line[i..]
}

fn parse_atx_heading(line: &str) -> Option<(usize, &str)> {
    let trimmed = trim_up_to_three_spaces(line);
    let level = trimmed.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &trimmed[level..];
    if !rest.is_empty() && !rest.starts_with(' ') && !rest.starts_with('\t') {
        return None;
    }
    let mut title = rest.trim();
    if let Some(stripped) = title.strip_suffix('#') {
        let candidate = stripped.trim_end_matches('#');
        if candidate.is_empty() || candidate.ends_with(' ') || candidate.ends_with('\t') {
            title = candidate.trim();
        }
    }
    Some((level, title))
}

fn heading_matches_strip_list(title: &str, strip_sections: &[String]) -> bool {
    let title_clean = title.trim();
    if title_clean.is_empty() {
        return false;
    }
    let title_slug = EntryId::slugify(title_clean);
    strip_sections.iter().any(|raw| {
        let target = raw.trim().trim_start_matches('#').trim();
        if target.is_empty() {
            return false;
        }
        title_clean.eq_ignore_ascii_case(target)
            || (!title_slug.is_empty() && title_slug == EntryId::slugify(target))
    })
}

fn strip_appendix_sections(body: &str, strip_sections: &[String]) -> String {
    let mut out = Vec::new();
    let mut fence: Option<FenceState> = None;
    let mut skip_level: Option<usize> = None;

    for raw_line in body.split('\n') {
        let line = raw_line.trim_end_matches('\r');
        if let Some(open) = fence {
            if is_fence_close(line, open) {
                fence = None;
            }
            if skip_level.is_none() {
                out.push(line);
            }
            continue;
        }
        if let Some(open) = parse_fence_open(line) {
            fence = Some(open);
            if skip_level.is_none() {
                out.push(line);
            }
            continue;
        }
        if let Some((level, title)) = parse_atx_heading(line) {
            if let Some(skip_l) = skip_level {
                if level <= skip_l {
                    skip_level = None;
                }
            }
            if skip_level.is_none() && heading_matches_strip_list(title, strip_sections) {
                skip_level = Some(level);
                continue;
            }
        }
        if skip_level.is_none() {
            out.push(line);
        }
    }
    out.join("\n")
}

fn strip_html_comments(body: &str) -> String {
    let lines: Vec<&str> = body.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    let mut out = Vec::new();
    let mut fence: Option<FenceState> = None;
    let mut in_comment = false;

    for (idx, &line) in lines.iter().enumerate() {
        if let Some(open) = fence {
            if is_fence_close(line, open) {
                fence = None;
            }
            out.push(line.to_owned());
            continue;
        }
        if !in_comment {
            if let Some(open) = parse_fence_open(line) {
                fence = Some(open);
                out.push(line.to_owned());
                continue;
            }
        }
        let remaining = &lines[(idx + 1)..];
        if let Some(cleaned) = strip_comments_from_line(line, remaining, &mut in_comment) {
            out.push(cleaned);
        }
    }
    out.join("\n")
}

fn find_matching_backtick_run(bytes: &[u8], from: usize, tick_len: usize) -> Option<usize> {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start == tick_len {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn find_comment_start_outside_code_spans(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run_start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            let tick_len = i - run_start;
            if let Some(close_end) = find_matching_backtick_run(bytes, i, tick_len) {
                i = close_end;
            }
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn has_closing_comment_ahead(rest_after_open: &str, remaining_lines: &[&str]) -> bool {
    if rest_after_open.contains("-->") {
        return true;
    }
    let mut fence: Option<FenceState> = None;
    for &line in remaining_lines {
        if let Some(open) = fence {
            if is_fence_close(line, open) {
                fence = None;
            }
            continue;
        }
        if let Some(open) = parse_fence_open(line) {
            fence = Some(open);
            continue;
        }
        if line.contains("-->") {
            return true;
        }
    }
    false
}

fn strip_comments_from_line(
    line: &str,
    remaining_lines: &[&str],
    in_comment: &mut bool,
) -> Option<String> {
    let mut rest = line;
    let mut out = String::with_capacity(line.len());
    let mut touched = false;

    loop {
        if *in_comment {
            touched = true;
            if let Some(end_idx) = rest.find("-->") {
                *in_comment = false;
                rest = &rest[(end_idx + 3)..];
                if out.ends_with(' ') && rest.starts_with(' ') {
                    rest = &rest[1..];
                }
            } else {
                break;
            }
        } else if let Some(start_idx) = find_comment_start_outside_code_spans(rest) {
            let after_open = &rest[(start_idx + 4)..];
            if !has_closing_comment_ahead(after_open, remaining_lines) {
                out.push_str(rest);
                break;
            }
            touched = true;
            out.push_str(&rest[..start_idx]);
            rest = after_open;
            *in_comment = true;
        } else {
            out.push_str(rest);
            break;
        }
    }

    if touched && out.trim().is_empty() {
        None
    } else if touched {
        Some(out.trim_end().to_owned())
    } else {
        Some(out)
    }
}

fn collapse_blank_lines(raw: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut prev_blank = false;
    for line in raw.split('\n') {
        let is_blank = line.trim().is_empty();
        if is_blank {
            if !out.is_empty() && !prev_blank {
                out.push("");
            }
            prev_blank = true;
        } else {
            out.push(line);
            prev_blank = false;
        }
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}
