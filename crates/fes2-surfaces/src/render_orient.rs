use crate::render::epistemic_badge;
use fes2_model::{EntryProjection, LeftOutItem, OrientOutcome, VerificationStatus};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_SUMMARY_TYPE_FIELDS: usize = 6;
const MAX_LEFT_OUT_TEXT_ITEMS: usize = 15;
const MAX_LINKED_FIELD_VALUE_CHARS: usize = 120;

pub(crate) fn render_orient_text(o: &OrientOutcome) -> String {
    if o.cold_copy {
        return o
            .focal_entry
            .as_ref()
            .map(render_cold_copy_text)
            .unwrap_or_default();
    }
    let mut lines = vec![format!("library: {}", o.library)];
    if o.from_index {
        lines.push("source: index (cached)".to_owned());
    }
    if !o.unreadable_kbs.is_empty() {
        let names: Vec<&str> = o.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        lines.push(format!("unreadable_kbs: {}", names.join(", ")));
    }
    if let Some(prof) = &o.profile {
        lines.push(format!("profile: {prof}"));
    }
    if let Some(lease) = &o.lease {
        let run_tag = lease
            .run_id
            .as_deref()
            .map(|r| format!(" run={r}"))
            .unwrap_or_default();
        lines.push(format!(
            "lease: {}:{} worker={}{} expires={}",
            lease.kb, lease.id, lease.worker_id, run_tag, lease.expires_at
        ));
    }
    if !o.epistemic_counts.is_empty() {
        let ep: Vec<String> = o
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("epistemic_counts: {}", ep.join(", ")));
    }
    for kb in &o.kbs {
        render_orient_kb_summary(kb, &mut lines);
    }
    render_orient_focal_and_sections(o, &mut lines);
    render_left_out_text(&o.left_out, &mut lines);
    lines.join("\n")
}

fn render_cold_copy_text(focal: &EntryProjection) -> String {
    let title = focal.title.trim();
    let body = focal.body.trim();
    let subtitle = focal
        .fields
        .get("subtitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut out = if !title.is_empty() && body_starts_with_title_heading(body, title) {
        if let Some(sub) = subtitle.filter(|sub| !body.contains(sub)) {
            let mut split = body.splitn(2, '\n');
            let first_line = split.next().unwrap_or("");
            let rest = split.next().unwrap_or("").trim_start();
            if rest.is_empty() {
                format!("{first_line}\n{sub}")
            } else {
                format!("{first_line}\n{sub}\n\n{rest}")
            }
        } else {
            body.to_owned()
        }
    } else {
        let mut buf = String::new();
        if !title.is_empty() {
            buf.push_str("# ");
            buf.push_str(title);
            buf.push('\n');
        }
        if let Some(sub) = subtitle {
            buf.push_str(sub);
            buf.push('\n');
        }
        if !buf.is_empty() && !body.is_empty() {
            buf.push('\n');
        }
        buf.push_str(body);
        buf.trim_end_matches('\n').to_owned()
    };

    if focal.body_truncated {
        out.push_str("\n[body truncated — increase --budget for full body]");
    }
    out
}

fn body_starts_with_title_heading(body: &str, title: &str) -> bool {
    body.lines().next().is_some_and(|first| {
        first
            .trim()
            .strip_prefix("# ")
            .is_some_and(|heading| heading.trim().eq_ignore_ascii_case(title))
    })
}

fn format_summary_type_fields(fields: &BTreeMap<String, String>) -> String {
    if fields.is_empty() {
        return "(base fields only)".to_owned();
    }
    let shown: Vec<&str> = fields
        .keys()
        .take(MAX_SUMMARY_TYPE_FIELDS)
        .map(String::as_str)
        .collect();
    if fields.len() > MAX_SUMMARY_TYPE_FIELDS {
        let remaining = fields.len() - MAX_SUMMARY_TYPE_FIELDS;
        format!(
            "{} (+{remaining} more; run 'fes schema' for full field catalog)",
            shown.join(", ")
        )
    } else {
        shown.join(", ")
    }
}

fn render_orient_kb_summary(kb: &fes2_model::KbOrientSummary, lines: &mut Vec<String>) {
    lines.push(format!("kb: {} ({} entries)", kb.kb, kb.total_entries));
    if let Some(desc) = &kb.description {
        lines.push(format!("  description: {desc}"));
    }
    lines.push("  schema_types:".to_owned());
    for (tname, tsum) in &kb.types {
        let cnt = kb.type_counts.get(tname).copied().unwrap_or(0);
        let fields_str = format_summary_type_fields(&tsum.fields);
        lines.push(format!("    - {tname} ({cnt}): {fields_str}"));
    }
    if !kb.relations.is_empty() {
        let rels: Vec<String> = kb
            .relations
            .iter()
            .map(|(k, v)| format!("{k} ({v})"))
            .collect();
        lines.push(format!("  relations: {}", rels.join(", ")));
    }
    if !kb.epistemic_counts.is_empty() {
        let ep: Vec<String> = kb
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("  epistemic: {}", ep.join(", ")));
    }
    if !kb.orient_profiles.is_empty() {
        lines.push(format!(
            "  orient_profiles: {}",
            kb.orient_profiles.join(", ")
        ));
    }
}

fn render_orient_focal_and_sections(o: &OrientOutcome, lines: &mut Vec<String>) {
    if let Some(focal) = &o.focal_entry {
        let index_tag = if focal.from_index {
            " [from_index]"
        } else {
            ""
        };
        lines.push(format!(
            "\n=== Focal Entry: {} [{}] ({}){} ===",
            focal.entry_ref,
            epistemic_badge(focal.epistemic.state),
            focal.path,
            index_tag
        ));
        if !focal.fields.is_empty() {
            lines.push("fields:".to_owned());
            for (k, v) in &focal.fields {
                lines.push(format!("  {k}={}", format_field_value(v)));
            }
            if !focal.body.trim().is_empty() {
                lines.push(String::new());
            }
        }
        lines.push(focal.body.trim().to_owned());
        if focal.body_truncated {
            lines.push("[body truncated — increase --budget for full body]".to_owned());
        }
        if !focal.meta_tail.is_empty() || !focal.meta_tail_omitted.is_empty() {
            render_focal_meta_tail(&focal.meta_tail, &focal.meta_tail_omitted, lines);
        }
    }
    for (sec_name, hits) in &o.sections {
        lines.push(format!("\n--- {sec_name} ({}) ---", hits.len()));
        for h in hits {
            lines.push(format!(
                "  - {} [{}] ({}) — {}",
                h.entry_ref,
                epistemic_badge(h.epistemic_state),
                h.entry_type,
                h.title
            ));
            let meta_pairs: Vec<String> = h
                .fields
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
                .map(|(k, v)| {
                    let formatted = format_field_value(v);
                    format!(
                        "{k}={}",
                        truncate_compact_value(&formatted, MAX_LINKED_FIELD_VALUE_CHARS)
                    )
                })
                .collect();
            if !meta_pairs.is_empty() {
                lines.push(format!("    fields: {}", meta_pairs.join(", ")));
            }
            if let Some(snip) = &h.snippet {
                for sline in snip.lines() {
                    lines.push(format!("    {sline}"));
                }
            }
        }
    }
}

fn render_left_out_text(left_out: &[LeftOutItem], lines: &mut Vec<String>) {
    if left_out.is_empty() {
        return;
    }
    lines.push(format!("\nleft_out ({}):", left_out.len()));
    for item in left_out.iter().take(MAX_LEFT_OUT_TEXT_ITEMS) {
        lines.push(format!(
            "  - [{}] {}: {}",
            item.section, item.id, item.reason
        ));
    }
    if left_out.len() > MAX_LEFT_OUT_TEXT_ITEMS {
        let more = left_out.len() - MAX_LEFT_OUT_TEXT_ITEMS;
        lines.push(format!("  ... (+{more} more)"));
    }
}

fn format_field_value(val: &Value) -> String {
    match val {
        Value::String(s) => s.replace(['\r', '\n'], " ").trim().to_owned(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(format_field_value).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(_) => val.to_string(),
    }
}

fn truncate_compact_value(raw: &str, max_chars: usize) -> String {
    if raw.chars().count() <= max_chars {
        return raw.to_owned();
    }
    let prefix: String = raw.chars().take(max_chars).collect();
    format!("{prefix}...")
}

fn render_focal_meta_tail(
    meta_tail: &[fes2_model::MetaRecordWithStatus],
    omitted: &BTreeMap<String, usize>,
    lines: &mut Vec<String>,
) {
    lines.push(format!("\n--- meta_tail ({}) ---", meta_tail.len()));
    for item in meta_tail {
        let status_label = match &item.verification_status {
            Some(VerificationStatus::Fresh) => " [FRESH]".to_owned(),
            Some(VerificationStatus::Stale { .. }) => " [STALE]".to_owned(),
            Some(VerificationStatus::Superseded { superseded_by }) => {
                format!(" [SUPERSEDED by {superseded_by}]")
            }
            None => String::new(),
        };
        let verdict_label = item
            .record
            .verdict
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|v| format!(" verdict={v}"))
            .unwrap_or_default();
        lines.push(format!(
            "  - {} {} ({}){}{}: {}",
            item.record.kind.as_str(),
            item.record.target,
            item.record.author,
            verdict_label,
            status_label,
            item.record.note
        ));
    }
    if !omitted.is_empty() {
        let summary: Vec<String> = omitted.iter().map(|(k, v)| format!("{k}={v}")).collect();
        lines.push(format!("  omitted older: {}", summary.join(", ")));
    }
}
