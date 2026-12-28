//! Text output for `fes orient`: the KB summary, the focal entry with its linked sections, and
//! what was left out. Also formats an entry as prose only (title, subtitle, body).

use crate::render::sanitize::{
    is_id_or_ref_value, sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::style::{format_lease_expiry, style_bold, style_dim, styled_epistemic_badge};
use crate::render::RenderView;
use fes2_model::{EntryProjection, LeftOutItem, OrientOutcome, VerificationStatus};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_SUMMARY_TYPE_FIELDS: usize = 6;
const MAX_LEFT_OUT_TEXT_ITEMS: usize = 15;
const MAX_LINKED_FIELD_VALUE_CHARS: usize = 120;

pub(crate) fn render_orient_text(o: &OrientOutcome, view: RenderView) -> String {
    if o.cold_copy {
        return o
            .focal_entry
            .as_ref()
            .map(|focal| render_cold_copy_text(o, focal))
            .unwrap_or_default();
    }
    let mut lines = vec![format!("library: {}", s_in(&o.library))];
    if o.from_index {
        lines.push("source: index (cached)".to_owned());
    }
    if !o.unreadable_kbs.is_empty() {
        let names: Vec<String> = o.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
        lines.push(format!("unreadable_kbs: {}", names.join(", ")));
    }
    if let Some(prof) = &o.profile {
        lines.push(format!("profile: {}", s_in(prof)));
    }
    if let Some(lease) = &o.lease {
        let run_tag = lease
            .run_id
            .as_deref()
            .map(|r| format!(" run={}", s_in(r)))
            .unwrap_or_default();
        lines.push(format!(
            "lease: {}:{} worker={}{} {} ({}) (release: fes queue release {}:{} --worker {})",
            s_in(&lease.kb),
            s_in(&lease.id),
            s_in(&lease.worker_id),
            run_tag,
            format_lease_expiry(lease.expires_at),
            lease.scope.label(),
            s_in(&lease.kb),
            s_in(&lease.id),
            s_in(&lease.worker_id)
        ));
    }
    for warning in &o.warnings {
        lines.push(format!("warning: {}", s_in(warning)));
    }
    if !o.epistemic_counts.is_empty() {
        let ep: Vec<String> = o
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!("epistemic_counts: {}", ep.join(", ")));
    }
    for kb in &o.kbs {
        render_orient_kb_summary(kb, &mut lines);
    }
    render_orient_focal_and_sections(o, view, &mut lines);
    render_left_out_text(&o.left_out, &mut lines);
    lines.join("\n")
}

pub(crate) fn format_cold_copy_prose(focal: &EntryProjection) -> String {
    format_cold_copy_prose_inner(focal, false)
}

pub(crate) fn format_cold_copy_prose_sanitized(focal: &EntryProjection) -> String {
    format_cold_copy_prose_inner(focal, true)
}

fn format_cold_copy_prose_inner(focal: &EntryProjection, sanitize: bool) -> String {
    let raw_title = focal.title.trim();
    let title = if sanitize {
        s_in(raw_title)
    } else {
        raw_title.to_owned()
    };
    let body_norm = if sanitize {
        s_ml(focal.body.trim())
    } else {
        focal.body.replace("\r\n", "\n").trim().to_owned()
    };
    let body = body_norm.as_str();
    let subtitle = focal
        .fields
        .get("subtitle")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| if sanitize { s_in(s) } else { s.to_owned() });

    if !title.is_empty() && body_starts_with_title_heading(body, &title) {
        let mut split = body.splitn(2, '\n');
        let first_line = split.next().unwrap_or("").trim_end_matches('\r');
        let rest = split.next().unwrap_or("").trim_start();
        if let Some(sub) = subtitle
            .as_deref()
            .filter(|sub| !starts_with_subtitle_line(rest, sub))
        {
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
            buf.push_str(&title);
            buf.push('\n');
        }
        if let Some(sub) = subtitle
            .as_deref()
            .filter(|sub| !starts_with_subtitle_line(body, sub))
        {
            buf.push_str(sub);
            buf.push('\n');
        }
        if !buf.is_empty() && !body.is_empty() {
            buf.push('\n');
        }
        buf.push_str(body);
        buf.trim_end_matches('\n').to_owned()
    }
}

pub(crate) fn extract_truncated_budget_words(
    o: &OrientOutcome,
    focal: &EntryProjection,
) -> Option<usize> {
    for item in &o.left_out {
        if item.reason.starts_with("truncated body from ") {
            if let Some(n) = parse_word_budget_from_reason(&item.reason) {
                return Some(n);
            }
        }
    }
    let kept = focal.body.split_whitespace().count();
    (kept > 0).then_some(kept)
}

fn parse_word_budget_from_reason(reason: &str) -> Option<usize> {
    if let Some(after) = reason.split("; budget ").nth(1) {
        if let Some(num) = after.split_whitespace().next().and_then(|s| s.parse().ok()) {
            return Some(num);
        }
    }
    let after = reason.split("exceeded ").nth(1)?;
    let num_str = after.split("-word ").next()?;
    num_str.trim().parse().ok()
}

fn format_body_truncated_text_hint(o: &OrientOutcome, focal: &EntryProjection) -> String {
    match extract_truncated_budget_words(o, focal) {
        Some(words) => {
            format!("[body truncated at {words} words — increase --budget for full body]")
        }
        None => "[body truncated — increase --budget for full body]".to_owned(),
    }
}

fn render_cold_copy_text(o: &OrientOutcome, focal: &EntryProjection) -> String {
    let mut out = format_cold_copy_prose_sanitized(focal);
    if focal.body_truncated {
        out.push('\n');
        out.push_str(&format_body_truncated_text_hint(o, focal));
    }
    out
}

fn starts_with_subtitle_line(text: &str, subtitle: &str) -> bool {
    text.lines()
        .map(|l| l.trim_end_matches('\r').trim())
        .find(|l| !l.is_empty())
        .is_some_and(|first| first.eq_ignore_ascii_case(subtitle))
}

fn body_starts_with_title_heading(body: &str, title: &str) -> bool {
    body.lines().next().is_some_and(|first| {
        first
            .trim_end_matches('\r')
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
    lines.push(format!(
        "kb: {} ({} entries)",
        s_in(&kb.kb),
        kb.total_entries
    ));
    if let Some(desc) = &kb.description {
        lines.push(format!("  description: {}", s_in(desc)));
    }
    lines.push("  schema_types:".to_owned());
    for (tname, tsum) in &kb.types {
        let cnt = kb.type_counts.get(tname).copied().unwrap_or(0);
        let fields_str = format_summary_type_fields(&tsum.fields);
        lines.push(format!(
            "    - {} ({cnt}): {}",
            s_in(tname),
            s_in(&fields_str)
        ));
        if let Some(protos) = tsum.protocols.as_ref() {
            if !protos.bound.is_empty() {
                let names: Vec<String> = protos.bound.iter().map(|p| s_in(p)).collect();
                lines.push(format!("      protocols: {}", names.join(", ")));
            }
            if let Some(cl) = protos.claimable.as_ref() {
                lines.push(crate::render::schema_protocols::format_orient_claimable_line(cl));
            }
        }
    }
    if !kb.relations.is_empty() {
        let rels: Vec<String> = kb
            .relations
            .iter()
            .map(|(k, v)| format!("{} ({})", s_in(k), s_in(v)))
            .collect();
        lines.push(format!("  relations: {}", rels.join(", ")));
    }
    if !kb.epistemic_counts.is_empty() {
        let ep: Vec<String> = kb
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!("  epistemic: {}", ep.join(", ")));
    }
    if !kb.orient_profiles.is_empty() {
        let profs: Vec<String> = kb.orient_profiles.iter().map(|p| s_in(p)).collect();
        lines.push(format!("  orient_profiles: {}", profs.join(", ")));
    }
}

fn render_orient_focal_and_sections(o: &OrientOutcome, view: RenderView, lines: &mut Vec<String>) {
    let terminal = view.terminal;
    let color = view.color;
    let show_hashes = !terminal.is_tty || view.verbose;
    if let Some(focal) = &o.focal_entry {
        let index_tag = if focal.from_index {
            " [from_index]"
        } else {
            ""
        };
        let badge = styled_epistemic_badge(focal.epistemic.state, color);
        if terminal.is_tty && !view.verbose && !focal.title.trim().is_empty() {
            lines.push(format!(
                "\n{}  {} [{badge}]{index_tag}",
                style_bold(&s_in(&focal.title), color),
                style_dim(&s_in(&focal.entry_ref), color),
            ));
        } else {
            lines.push(format!(
                "\n=== Focal Entry: {} [{badge}] ({}){} ===",
                s_in(&focal.entry_ref),
                s_in(&focal.path),
                index_tag
            ));
        }
        if show_hashes && !focal.content_hash.is_empty() {
            lines.push(format!("content_hash: {}", s_in(&focal.content_hash)));
        }
        if show_hashes && focal.body_truncated && !focal.frontmatter_hash.is_empty() {
            lines.push(format!(
                "frontmatter_hash: {}",
                s_in(&focal.frontmatter_hash)
            ));
        }
        if !focal.fields.is_empty() {
            lines.push("fields:".to_owned());
            for (k, v) in &focal.fields {
                lines.push(format!(
                    "  {}={}",
                    s_in(k),
                    s_in(&format_field_value_raw(v))
                ));
            }
            if !focal.body.trim().is_empty() {
                lines.push(String::new());
            }
        }
        lines.push(s_ml(focal.body.trim()));
        if focal.body_truncated {
            lines.push(format_body_truncated_text_hint(o, focal));
        }
        if !focal.meta_tail.is_empty() || !focal.meta_tail_omitted.is_empty() {
            render_focal_meta_tail(&focal.meta_tail, &focal.meta_tail_omitted, lines);
        }
    }
    let linked_budget = terminal.compact_field_budget(MAX_LINKED_FIELD_VALUE_CHARS);
    for (sec_name, hits) in &o.sections {
        lines.push(format!("\n--- {} ({}) ---", s_in(sec_name), hits.len()));
        for h in hits {
            lines.push(format!(
                "  - {} [{}] ({}) — {}",
                s_in(&h.entry_ref),
                styled_epistemic_badge(h.epistemic_state, color),
                s_in(&h.entry_type),
                s_in(&h.title)
            ));
            let meta_pairs: Vec<String> = h
                .fields
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
                .map(|(k, v)| {
                    let raw = format_field_value_raw(v);
                    let rendered = if terminal.is_wide_non_tty() && is_id_or_ref_value(k, v) {
                        s_in(&raw)
                    } else {
                        truncate_compact_value(&raw, linked_budget)
                    };
                    format!("{}={rendered}", s_in(k))
                })
                .collect();
            if !meta_pairs.is_empty() {
                lines.push(format!("    fields: {}", meta_pairs.join(", ")));
            }
            if let Some(snip) = &h.snippet {
                for sline in snip.lines() {
                    lines.push(format!("    {}", s_in(sline)));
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
            s_in(&item.section),
            s_in(&item.id),
            s_in(&item.reason)
        ));
    }
    if left_out.len() > MAX_LEFT_OUT_TEXT_ITEMS {
        let more = left_out.len() - MAX_LEFT_OUT_TEXT_ITEMS;
        lines.push(format!("  ... (+{more} more)"));
    }
}

fn format_field_value_raw(val: &Value) -> String {
    match val {
        Value::String(s) => s
            .replace("\r\n", " ")
            .replace(['\r', '\n'], " ")
            .trim()
            .to_owned(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".to_owned(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(format_field_value_raw).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(_) => val.to_string(),
    }
}

fn truncate_compact_value(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    let clean = s_in(&prefix);
    if chars.next().is_some() {
        format!("{clean}...")
    } else {
        clean
    }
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
            s_in(&item.record.target),
            s_in(&item.record.author),
            s_in(&verdict_label),
            s_in(&status_label),
            s_in(&item.record.note)
        ));
    }
    if !omitted.is_empty() {
        let summary: Vec<String> = omitted
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!("  omitted older: {}", summary.join(", ")));
    }
}
