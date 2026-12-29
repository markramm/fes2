//! Text and Markdown output for meta records, stale-verification diffs, neighbors and inlined
//! meta fields, and the helpers that shorten field values for one-line display.

use crate::render::markdown::esc_cell;
use crate::render::sanitize::{
    is_id_or_ref_value, looks_like_entry_ref, sanitize_terminal_inline as s_in,
    sanitize_terminal_multiline as s_ml,
};
use crate::render::{epistemic_badge, RenderOptions, RenderView};
use fes2_model::{
    MetaInlineOutcome, MetaKind, MetaOutcome, MetaStaleDiffOutcome, NeighborsOutcome,
    StaleAnchorDiff, VerificationStatus,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const MAX_QUERY_FIELD_CHARS: usize = 80;
const MAX_COMPACT_META_NOTE_CHARS: usize = 120;

pub(crate) fn truncate_utf8_single_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    let clean = s_in(&prefix);
    if chars.next().is_some() {
        format!("{clean}...")
    } else {
        clean
    }
}

fn format_untruncated_field_value(val: &Value) -> String {
    match val {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s_in(s),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(format_untruncated_field_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(_) => s_in(&serde_json::to_string(val).unwrap_or_else(|_| "{}".to_owned())),
    }
}

fn format_compact_field_value(key: &str, val: &Value, terminal: RenderOptions) -> String {
    if terminal.is_wide_non_tty() && is_id_or_ref_value(key, val) {
        return format_untruncated_field_value(val);
    }
    let field_max = terminal.compact_field_budget(MAX_QUERY_FIELD_CHARS);
    let item_max = terminal.compact_field_budget(40);
    match val {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => truncate_utf8_single_line(s, field_max),
        Value::Array(items) => {
            let wide_non_tty = terminal.is_wide_non_tty();
            let has_ref_item = wide_non_tty
                && items
                    .iter()
                    .any(|item| item.as_str().is_some_and(looks_like_entry_ref));
            let parts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Value::String(s) if wide_non_tty && looks_like_entry_ref(s) => s_in(s),
                    Value::String(s) => truncate_utf8_single_line(s, item_max),
                    Value::Null => "null".to_owned(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => n.to_string(),
                    Value::Array(_) | Value::Object(_) => {
                        let raw = serde_json::to_string(item).unwrap_or_else(|_| "{}".to_owned());
                        truncate_utf8_single_line(&raw, item_max)
                    }
                })
                .collect();
            let joined = format!("[{}]", parts.join(", "));
            if has_ref_item {
                joined
            } else {
                truncate_utf8_single_line(&joined, field_max)
            }
        }
        Value::Object(_) => {
            let raw = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_owned());
            truncate_utf8_single_line(&raw, field_max)
        }
    }
}

pub(crate) fn format_query_hit_fields(
    fields: &BTreeMap<String, Value>,
    terminal: RenderOptions,
) -> Option<String> {
    if fields.is_empty() {
        return None;
    }
    let has_non_base = fields
        .keys()
        .any(|k| !matches!(k.as_str(), "id" | "title" | "type"));
    let parts: Vec<String> = fields
        .iter()
        .filter(|(k, _)| !has_non_base || !matches!(k.as_str(), "id" | "title" | "type"))
        .map(|(k, v)| format!("{}={}", s_in(k), format_compact_field_value(k, v, terminal)))
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

pub(crate) fn slice_meta_for_limit(m: &MetaOutcome, limit: usize) -> MetaOutcome {
    if m.records.len() <= limit {
        return m.clone();
    }
    let start = m.records.len().saturating_sub(limit);
    let mut cloned = m.clone();
    cloned.records = m.records[start..].to_vec();
    cloned
}

pub(crate) fn render_meta_text(m: &MetaOutcome, view: RenderView) -> String {
    let total = m.records.len();
    let mut lines = vec![format!(
        "[{}] {}:{} epistemic=[{}] records={total}",
        s_in(&m.library),
        s_in(&m.kb),
        s_in(&m.id),
        epistemic_badge(m.epistemic.state),
    )];
    for warn in &m.warnings {
        lines.push(format!("  warning: {}", s_in(warn)));
    }
    let resolved_ids: HashSet<&str> = m
        .records
        .iter()
        .filter(|w| w.record.resolved)
        .filter_map(|w| w.record.supersedes.as_deref())
        .collect();

    if view.meta_latest_only {
        if let Some(last) = m.records.last() {
            lines.push(format_meta_record_line(
                last,
                m.epistemic.open_challenges,
                &resolved_ids,
                view.meta_compact,
            ));
        }
        if total > 1 {
            let prior = total - 1;
            lines.push(format!(
                "  ({prior} earlier record(s) omitted; run 'fes meta list {}:{} --compact' to view history)",
                s_in(&m.kb),
                s_in(&m.id)
            ));
        }
        return lines.join("\n");
    }

    let slice = match view.meta_limit {
        Some(lim) if total > lim => &m.records[total - lim..],
        Some(_) | None => &m.records[..],
    };
    for item in slice {
        lines.push(format_meta_record_line(
            item,
            m.epistemic.open_challenges,
            &resolved_ids,
            view.meta_compact,
        ));
        if let Some(diff) = &item.stale_diff {
            append_stale_diff_lines(&mut lines, diff, view.meta_compact);
        }
    }
    if let Some(lim) = view.meta_limit {
        if total > lim {
            lines.push(format!(
                "  (... showing latest {lim} of {total} record(s); omit --limit for all)"
            ));
        }
    }
    lines.join("\n")
}

fn format_meta_record_line(
    item: &fes2_model::MetaRecordWithStatus,
    open_challenges: usize,
    resolved_ids: &HashSet<&str>,
    compact: bool,
) -> String {
    let rec = &item.record;
    let is_contradicting_sweep = rec.kind == MetaKind::Sweep
        && rec.verdict.as_deref().is_some_and(|v| {
            matches!(
                v.to_ascii_lowercase().as_str(),
                "contradicts" | "falsifies" | "refutes"
            )
        });
    let status_label = match &item.verification_status {
        Some(VerificationStatus::Fresh) => " [FRESH]".to_owned(),
        Some(VerificationStatus::Stale { .. }) => " [STALE]".to_owned(),
        Some(VerificationStatus::Superseded { superseded_by }) => {
            format!(" [SUPERSEDED by {}]", s_in(superseded_by))
        }
        None if rec.kind == MetaKind::Challenge || is_contradicting_sweep => {
            if rec.resolved || resolved_ids.contains(rec.id.as_str()) || open_challenges == 0 {
                " [RESOLVED]".to_owned()
            } else {
                " [OPEN]".to_owned()
            }
        }
        None => String::new(),
    };
    let verdict_label = rec
        .verdict
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(String::new, |v| format!(" verdict={}", s_in(v)));
    let note_text = if compact {
        truncate_utf8_single_line(&rec.note, MAX_COMPACT_META_NOTE_CHARS)
    } else {
        s_in(&rec.note)
    };
    format!(
        "  - {} {} {} ({}){}{}: {}",
        s_in(&rec.id),
        rec.kind.as_str(),
        s_in(&rec.target),
        s_in(&rec.author),
        verdict_label,
        status_label,
        note_text
    )
}

pub(crate) fn render_meta_markdown(m: &MetaOutcome, view: RenderView) -> String {
    let total = m.records.len();
    let mut lines = vec![
        format!(
            "## Meta Ledger: `{}:{}` [{}] ({total} records)",
            s_in(&m.kb),
            s_in(&m.id),
            epistemic_badge(m.epistemic.state),
        ),
        String::new(),
    ];
    if m.records.is_empty() {
        lines.push("_No meta records._".to_owned());
        return lines.join("\n");
    }
    let sliced = if view.meta_latest_only {
        Some(slice_meta_for_limit(m, 1))
    } else {
        view.meta_limit.map(|lim| slice_meta_for_limit(m, lim))
    };
    let records = sliced.as_ref().map_or(&m.records[..], |s| &s.records[..]);
    lines.push("| Kind | Target | Author | Verdict | Note |".to_owned());
    lines.push("| --- | --- | --- | --- | --- |".to_owned());
    for item in records {
        let note_text = if view.meta_compact {
            truncate_utf8_single_line(&item.record.note, MAX_COMPACT_META_NOTE_CHARS)
        } else {
            item.record.note.clone()
        };
        lines.push(format!(
            "| `{}` | `{}` | {} | {} | {} |",
            item.record.kind.as_str(),
            esc_cell(&item.record.target),
            esc_cell(&item.record.author),
            esc_cell(item.record.verdict.as_deref().unwrap_or("-")),
            esc_cell(&note_text)
        ));
    }
    if view.meta_latest_only && total > 1 {
        let prior = total - 1;
        lines.push(String::new());
        lines.push(format!(
            "_({prior} earlier record(s) omitted; run `fes meta list {}:{} --compact` to view history)_",
            s_in(&m.kb),
            s_in(&m.id)
        ));
    } else if let Some(lim) = view.meta_limit {
        if total > lim {
            lines.push(String::new());
            lines.push(format!(
                "_(... showing latest {lim} of {total} record(s); omit `--limit` for all)_"
            ));
        }
    }
    lines.join("\n")
}

fn append_stale_diff_lines(lines: &mut Vec<String>, diff: &StaleAnchorDiff, compact: bool) {
    lines.push(format!(
        "    stale_diff [reason={}] target={}",
        s_in(&diff.reason),
        s_in(&diff.target)
    ));
    if compact {
        return;
    }
    if let Some(unified) = &diff.unified_diff {
        for line in unified.trim_end().lines() {
            lines.push(format!("      {}", s_ml(line)));
        }
        return;
    }
    if diff.reason == "modified_beyond_excerpt" {
        lines.push("      (change occurred beyond the 8 KiB anchored excerpt boundary)".to_owned());
        return;
    }
    if let Some(prior) = &diff.prior_excerpt {
        lines.push(format!(
            "      prior: {}",
            truncate_utf8_single_line(prior, MAX_COMPACT_META_NOTE_CHARS)
        ));
    }
    match &diff.current_excerpt {
        Some(curr) => lines.push(format!(
            "      current: {}",
            truncate_utf8_single_line(curr, MAX_COMPACT_META_NOTE_CHARS)
        )),
        None => lines.push("      current: <removed>".to_owned()),
    }
}

pub(crate) fn render_meta_stale_diff_text(m: &MetaStaleDiffOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} epistemic=[{}] stale_diffs={}",
        s_in(&m.library),
        s_in(&m.kb),
        s_in(&m.id),
        epistemic_badge(m.epistemic.state),
        m.stale_count,
    )];
    if m.diffs.is_empty() {
        lines.push("  (no stale verification anchors)".to_owned());
        return lines.join("\n");
    }
    for entry in &m.diffs {
        lines.push(format!(
            "  - {} {} ({}) [{}]: {}",
            s_in(&entry.record_id),
            s_in(&entry.target),
            s_in(&entry.author),
            s_in(&entry.diff.reason),
            truncate_utf8_single_line(&entry.note, MAX_COMPACT_META_NOTE_CHARS),
        ));
        if let Some(unified) = &entry.diff.unified_diff {
            for line in unified.trim_end().lines() {
                lines.push(format!("    {}", s_ml(line)));
            }
        } else if entry.diff.reason == "modified_beyond_excerpt" {
            lines.push(
                "    (change occurred beyond the 8 KiB anchored excerpt boundary)".to_owned(),
            );
        } else {
            if let Some(prior) = &entry.diff.prior_excerpt {
                lines.push(format!(
                    "    prior: {}",
                    truncate_utf8_single_line(prior, MAX_COMPACT_META_NOTE_CHARS)
                ));
            }
            match &entry.diff.current_excerpt {
                Some(curr) => lines.push(format!(
                    "    current: {}",
                    truncate_utf8_single_line(curr, MAX_COMPACT_META_NOTE_CHARS)
                )),
                None => lines.push("    current: <removed>".to_owned()),
            }
        }
    }
    lines.join("\n")
}

pub(crate) fn render_meta_stale_diff_markdown(m: &MetaStaleDiffOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Stale Verification Diffs: `{}:{}` [{}] ({})",
            s_in(&m.kb),
            s_in(&m.id),
            epistemic_badge(m.epistemic.state),
            m.stale_count,
        ),
        String::new(),
    ];
    if m.diffs.is_empty() {
        lines.push("_No stale verification anchors._".to_owned());
        return lines.join("\n");
    }
    for entry in &m.diffs {
        lines.push(format!(
            "### `{}` on `{}` (`{}`)",
            s_in(&entry.record_id),
            esc_cell(&entry.target),
            s_in(&entry.diff.reason)
        ));
        lines.push(String::new());
        if let Some(unified) = &entry.diff.unified_diff {
            lines.push("```diff".to_owned());
            lines.push(s_ml(unified.trim_end()));
            lines.push("```".to_owned());
        } else {
            lines.push(format!(
                "- Prior: `{}`",
                s_ml(
                    entry
                        .diff
                        .prior_excerpt
                        .as_deref()
                        .unwrap_or("<unavailable>")
                )
            ));
            lines.push(format!(
                "- Current: `{}`",
                s_ml(entry.diff.current_excerpt.as_deref().unwrap_or("<removed>"))
            ));
        }
        lines.push(String::new());
    }
    lines.join("\n").trim_end().to_owned()
}

pub(crate) fn render_neighbors_text(n: &NeighborsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} ({} edges)",
        s_in(&n.library),
        s_in(&n.kb),
        s_in(&n.id),
        n.edges.len()
    )];
    for e in &n.edges {
        let ep_str = crate::render::format_neighbor_status(e);
        let hop_tag = if e.hop > 1 {
            format!(
                " [hop={} via={}]",
                e.hop,
                s_in(e.via.as_deref().unwrap_or("-"))
            )
        } else {
            String::new()
        };
        lines.push(format!(
            "  {} --{}--> {}:{} [{}]{hop_tag}",
            s_in(&e.direction.to_string()),
            s_in(&e.relation),
            s_in(&e.kb),
            s_in(&e.id),
            s_in(&ep_str)
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_meta_inline_text(m: &MetaInlineOutcome) -> String {
    let kbs: Vec<String> = m.kbs_processed.iter().map(|k| s_in(k)).collect();
    let mut lines = vec![format!(
        "[{}] meta inline (dry_run={}): scanned={} updated={} records_written={} kbs=[{}]",
        s_in(&m.library),
        m.dry_run,
        m.entries_scanned,
        m.entries_updated,
        m.meta_records_written,
        kbs.join(", ")
    )];
    if !m.inlined_fields.is_empty() {
        let pairs: Vec<String> = m
            .inlined_fields
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!("  inlined_fields: {}", pairs.join(", ")));
    }
    for st in &m.stale_records {
        lines.push(format!(
            "  stale: {} ({}): {}",
            s_in(&st.record_id),
            s_in(&st.field),
            s_in(&st.reason)
        ));
    }
    for orph in &m.orphaned_records {
        lines.push(format!(
            "  orphaned: {} ({}): {}",
            s_in(&orph.record_id),
            s_in(&orph.field),
            s_in(&orph.reason)
        ));
    }
    for diff in &m.diffs {
        lines.push(String::new());
        lines.push(s_ml(diff.trim_end()));
    }
    for warn in &m.warnings {
        lines.push(format!("  warning: {}", s_in(warn)));
    }
    lines.join("\n")
}

pub(crate) fn render_meta_inline_markdown(m: &MetaInlineOutcome) -> String {
    let kbs: Vec<String> = m.kbs_processed.iter().map(|k| s_in(k)).collect();
    let mut lines = vec![
        format!("## Meta Inline (`{}`)", s_in(&m.library)),
        String::new(),
        format!(
            "- Dry run: `{}` | Scanned: {} | Updated: {} | Records written: {} | KBs: `{}`",
            m.dry_run,
            m.entries_scanned,
            m.entries_updated,
            m.meta_records_written,
            kbs.join("`, `")
        ),
    ];
    if !m.inlined_fields.is_empty() {
        let pairs: Vec<String> = m
            .inlined_fields
            .iter()
            .map(|(k, v)| format!("`{}`={v}", s_in(k)))
            .collect();
        lines.push(format!("- Inlined fields: {}", pairs.join(", ")));
    }
    for warn in &m.warnings {
        lines.push(format!("- Warning: {}", s_in(warn)));
    }
    lines.join("\n")
}
