use crate::library::KbHandle;
use fes2_model::schema::{parse_cold_copy_strip_sections_yaml, DEFAULT_COLD_COPY_STRIP_SECTIONS};
use fes2_model::{EntryId, EntryProjection, EpistemicState, EpistemicSummary};
use serde_json::Value;

pub(crate) fn resolve_cold_copy_strip_sections(handle: Option<&KbHandle>) -> Vec<String> {
    if let Some(h) = handle {
        if let Ok(raw) = std::fs::read_to_string(h.root_dir().join("kb.yaml")) {
            if let Ok(Some(configured)) = parse_cold_copy_strip_sections_yaml(&raw) {
                return configured;
            }
        }
    }
    DEFAULT_COLD_COPY_STRIP_SECTIONS
        .iter()
        .map(|s| (*s).to_owned())
        .collect()
}

pub(crate) fn strip_for_cold_copy(focal: &mut EntryProjection, handle: Option<&KbHandle>) {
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
    focal.spans.clear();
    focal.path.clear();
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
    let strip_sections = resolve_cold_copy_strip_sections(handle);
    focal.body = scrub_cold_copy_body(&focal.body, &strip_sections);
}

pub(crate) fn scrub_cold_copy_body(body: &str, strip_sections: &[String]) -> String {
    let without_sections = strip_appendix_sections(body, strip_sections);
    let without_comments = strip_html_comments(&without_sections);
    collapse_blank_lines(&without_comments)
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
    let mut out = Vec::new();
    let mut fence: Option<FenceState> = None;
    let mut in_comment = false;

    for raw_line in body.split('\n') {
        let line = raw_line.trim_end_matches('\r');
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
        if let Some(cleaned) = strip_comments_from_line(line, &mut in_comment) {
            out.push(cleaned);
        }
    }
    out.join("\n")
}

fn strip_comments_from_line(line: &str, in_comment: &mut bool) -> Option<String> {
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
        } else if let Some(start_idx) = rest.find("<!--") {
            touched = true;
            out.push_str(&rest[..start_idx]);
            rest = &rest[(start_idx + 4)..];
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
