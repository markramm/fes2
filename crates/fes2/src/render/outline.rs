//! Lines that tell the reader what a query result leaves out (filters applied or dropped,
//! truncation, skipped files), and the rendering of an entry's outline.
//!
//! Every string is escaped with `sanitize_terminal_inline` (`s_in`) first.

use crate::render::sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{EntryHit, EntryOutline, QueryOutcome};

fn join_sanitized(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn hit_model_truncation_tag(hit: &EntryHit) -> &'static str {
    if hit.body_truncated_by_model {
        " [body_truncated_by_model]"
    } else {
        ""
    }
}

/// One line that names the files a read left out, so a missing entry is not a silent one.
pub(crate) fn skipped_files_note(skipped: &[String]) -> Option<String> {
    const SHOWN: usize = 3;
    if skipped.is_empty() {
        return None;
    }
    let noun = if skipped.len() == 1 { "file" } else { "files" };
    let mut names = join_sanitized(&skipped[..skipped.len().min(SHOWN)]);
    if skipped.len() > SHOWN {
        names.push_str(&format!(" and {} more", skipped.len() - SHOWN));
    }
    Some(format!(
        "skipped {} unreadable {noun}: {names} (run lint to see what is wrong)",
        skipped.len()
    ))
}

/// One line that says a `graph.*` walk was cut short, so its result is not read as the whole one.
pub(crate) fn graph_truncated_note(truncated: bool) -> Option<String> {
    truncated.then(|| {
        "graph_truncated: a graph walk stopped at its visit cap, so entries may be missing (or \
         extra, for a `!=` graph filter); name fewer relations or set a lower graph.max_depth"
            .to_owned()
    })
}

pub(crate) fn append_query_transparency_text(lines: &mut Vec<String>, q: &QueryOutcome) {
    lines.extend(skipped_files_note(&q.skipped_files));
    if !q.filters_applied.is_empty() {
        lines.push(format!("filters: {}", join_sanitized(&q.filters_applied)));
    }
    if !q.filters_dropped.is_empty() {
        lines.push(format!(
            "filters_dropped: {}",
            join_sanitized(&q.filters_dropped)
        ));
    }
    if let Some(trunc) = &q.truncated_by {
        lines.push(format!(
            "truncated_by: {} (showing {}/{})",
            s_in(trunc),
            q.hits.len(),
            q.total
        ));
    }
    lines.extend(graph_truncated_note(q.graph_truncated));
    if q.body_truncated_by_model {
        lines.push(
            "note: one or more hits had body_truncated_by_model=true (chunked/windowed for model)"
                .to_owned(),
        );
    }
}

pub(crate) fn append_query_transparency_markdown(lines: &mut Vec<String>, q: &QueryOutcome) {
    lines.extend(skipped_files_note(&q.skipped_files).map(|note| format!("- {note}")));
    if !q.filters_applied.is_empty() {
        lines.push(format!(
            "- Filters applied: `{}`",
            q.filters_applied
                .iter()
                .map(|s| s_in(s))
                .collect::<Vec<_>>()
                .join("`, `")
        ));
    }
    if !q.filters_dropped.is_empty() {
        lines.push(format!(
            "- Filters dropped: `{}`",
            q.filters_dropped
                .iter()
                .map(|s| s_in(s))
                .collect::<Vec<_>>()
                .join("`, `")
        ));
    }
    if let Some(trunc) = &q.truncated_by {
        lines.push(format!(
            "- Truncated by: `{}` ({}/{})",
            s_in(trunc),
            q.hits.len(),
            q.total
        ));
    }
    lines.extend(graph_truncated_note(q.graph_truncated).map(|note| format!("- {note}")));
    if q.body_truncated_by_model {
        lines.push("- Body truncated by model: `true`".to_owned());
    }
}

pub(crate) fn render_entry_outline_text(lines: &mut Vec<String>, outline: &EntryOutline) {
    lines.push(format!(
        "outline: {} lines, {} bytes ({} headings, {} block anchors)",
        outline.total_lines,
        outline.total_bytes,
        outline.headings.len(),
        outline.block_anchors.len()
    ));
    if !outline.headings.is_empty() {
        lines.push("headings:".to_owned());
        for h in &outline.headings {
            let hashes = "#".repeat(usize::from(h.level.clamp(1, 6)));
            let anchor_tag = h
                .anchor
                .as_deref()
                .map(|a| format!(" (#{})", s_in(a)))
                .unwrap_or_default();
            lines.push(format!(
                "  {hashes} {} [L{}-L{}]{anchor_tag}",
                s_in(&h.text),
                h.start_line,
                h.end_line
            ));
        }
    }
    if !outline.block_anchors.is_empty() {
        lines.push("block_anchors:".to_owned());
        for b in &outline.block_anchors {
            let span = if b.start_line == b.end_line {
                format!("L{}", b.line)
            } else {
                format!("L{}-L{}", b.start_line, b.end_line)
            };
            lines.push(format!(
                "  ^{} [{span}]: {}",
                s_in(&b.block_id),
                s_in(&b.preview)
            ));
        }
    }
}

pub(crate) fn render_entry_outline_markdown(lines: &mut Vec<String>, outline: &EntryOutline) {
    lines.push(format!(
        "- Outline: {} lines, {} bytes ({} headings, {} block anchors)",
        outline.total_lines,
        outline.total_bytes,
        outline.headings.len(),
        outline.block_anchors.len()
    ));
    if !outline.headings.is_empty() {
        lines.push(String::new());
        lines.push("## Headings".to_owned());
        lines.push(String::new());
        for h in &outline.headings {
            let hashes = "#".repeat(usize::from(h.level.clamp(1, 6)));
            let anchor_tag = h
                .anchor
                .as_deref()
                .map(|a| format!(" (`#{}`)", s_in(a)))
                .unwrap_or_default();
            lines.push(format!(
                "- `{hashes} {}` [L{}-L{}]{anchor_tag}",
                s_in(&h.text),
                h.start_line,
                h.end_line
            ));
        }
    }
    if !outline.block_anchors.is_empty() {
        lines.push(String::new());
        lines.push("## Block Anchors".to_owned());
        lines.push(String::new());
        for b in &outline.block_anchors {
            let span = if b.start_line == b.end_line {
                format!("L{}", b.line)
            } else {
                format!("L{}-L{}", b.start_line, b.end_line)
            };
            lines.push(format!(
                "- `^{}` [{span}]: {}",
                s_in(&b.block_id),
                s_in(&b.preview)
            ));
        }
    }
}
