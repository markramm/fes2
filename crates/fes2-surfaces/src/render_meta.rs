use crate::render::{epistemic_badge, RenderView};
use crate::render_markdown::esc_cell;
use fes2_model::{MetaKind, MetaOutcome, VerificationStatus};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

const MAX_QUERY_FIELD_CHARS: usize = 80;
const MAX_COMPACT_META_NOTE_CHARS: usize = 120;

pub(crate) fn truncate_utf8_single_line(raw: &str, max_chars: usize) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

fn format_compact_field_value(val: &Value) -> String {
    match val {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => truncate_utf8_single_line(s, MAX_QUERY_FIELD_CHARS),
        Value::Array(items) => {
            let parts: Vec<String> = items
                .iter()
                .map(|item| match item {
                    Value::String(s) => truncate_utf8_single_line(s, 40),
                    Value::Null => "null".to_owned(),
                    Value::Bool(b) => b.to_string(),
                    Value::Number(n) => n.to_string(),
                    Value::Array(_) | Value::Object(_) => {
                        let raw = serde_json::to_string(item).unwrap_or_else(|_| "{}".to_owned());
                        truncate_utf8_single_line(&raw, 40)
                    }
                })
                .collect();
            truncate_utf8_single_line(&format!("[{}]", parts.join(", ")), MAX_QUERY_FIELD_CHARS)
        }
        Value::Object(_) => {
            let raw = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_owned());
            truncate_utf8_single_line(&raw, MAX_QUERY_FIELD_CHARS)
        }
    }
}

pub(crate) fn format_query_hit_fields(fields: &BTreeMap<String, Value>) -> Option<String> {
    if fields.is_empty() {
        return None;
    }
    let has_non_base = fields
        .keys()
        .any(|k| !matches!(k.as_str(), "id" | "title" | "type"));
    let parts: Vec<String> = fields
        .iter()
        .filter(|(k, _)| !has_non_base || !matches!(k.as_str(), "id" | "title" | "type"))
        .map(|(k, v)| format!("{k}={}", format_compact_field_value(v)))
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
        m.library,
        m.kb,
        m.id,
        epistemic_badge(m.epistemic.state),
    )];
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
                m.kb, m.id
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
            format!(" [SUPERSEDED by {superseded_by}]")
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
        .map_or_else(String::new, |v| format!(" verdict={v}"));
    let note_text = if compact {
        truncate_utf8_single_line(&rec.note, MAX_COMPACT_META_NOTE_CHARS)
    } else {
        rec.note.clone()
    };
    format!(
        "  - {} {} {} ({}){}{}: {}",
        rec.id,
        rec.kind.as_str(),
        rec.target,
        rec.author,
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
            m.kb,
            m.id,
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
            item.record.verdict.as_deref().unwrap_or("-"),
            esc_cell(&note_text)
        ));
    }
    if view.meta_latest_only && total > 1 {
        let prior = total - 1;
        lines.push(String::new());
        lines.push(format!(
            "_({prior} earlier record(s) omitted; run `fes meta list {}:{} --compact` to view history)_",
            m.kb, m.id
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
