//! Text, Markdown, and MCP summary renderers for `ClaimsOutcome` and entry `meta_tail`.

use crate::mcp_summary::{ep_label, first_line_preview};
use crate::render::epistemic_badge;
use crate::render_markdown::esc_cell;
use crate::render_meta::truncate_utf8_single_line;
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{
    ClaimItem, ClaimsOutcome, EntryProjection, MetaRecordWithStatus, VerificationStatus,
};
use serde_json::Value;

const MAX_CLAIM_PREVIEW_CHARS: usize = 100;

fn claim_preview(val: &Value) -> String {
    if let Some(obj) = val.as_object() {
        for key in ["assertion", "value", "text", "span", "statement", "url"] {
            if let Some(raw) = obj.get(key).and_then(Value::as_str) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    return truncate_utf8_single_line(trimmed, MAX_CLAIM_PREVIEW_CHARS);
                }
            }
        }
    }
    let raw = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_owned());
    truncate_utf8_single_line(&raw, MAX_CLAIM_PREVIEW_CHARS)
}

fn format_claim_line(item: &ClaimItem) -> String {
    let cid = item
        .id
        .as_deref()
        .map_or_else(|| format!("#{}", item.index), s_in);
    let ctype = item
        .claim_type
        .as_deref()
        .map(|t| format!(" (type={})", s_in(t)))
        .unwrap_or_default();
    let v = &item.verification;
    let outcome = v
        .outcome
        .as_deref()
        .map_or_else(|| "unverified".to_owned(), s_in);
    let read_part = v
        .read
        .as_deref()
        .map(|r| format!(" read={}", s_in(r)))
        .unwrap_or_default();
    let verifier_part = v
        .verifier
        .as_deref()
        .map(|ver| format!(" verifier={}", s_in(ver)))
        .unwrap_or_default();
    let status_part = if v.stale {
        " [STALE]"
    } else if v.record_id.is_some() {
        " [FRESH]"
    } else {
        ""
    };
    let rec_part = v
        .record_id
        .as_deref()
        .map(|rid| format!(" ({})", s_in(rid)))
        .unwrap_or_default();
    let preview = claim_preview(&item.claim);
    format!(
        "  - [{idx}] {cid}{ctype} outcome={outcome}{read_part}{verifier_part}{status_part}{rec_part}: {preview}",
        idx = item.index
    )
}

pub(crate) fn render_claims_text(c: &ClaimsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {} epistemic=[{}] claims={}/{}",
        s_in(&c.library),
        s_in(&c.entry_ref),
        epistemic_badge(c.epistemic.state),
        c.matched_claims,
        c.total_claims,
    )];
    for warn in &c.warnings {
        lines.push(format!("  warning: {}", s_in(warn)));
    }
    if c.claims.is_empty() {
        if c.total_claims == 0 {
            lines.push("  (no claims)".to_owned());
        } else {
            lines.push("  (no claims match filters)".to_owned());
        }
        return lines.join("\n");
    }
    for item in &c.claims {
        lines.push(format_claim_line(item));
    }
    lines.join("\n")
}

pub(crate) fn render_claims_markdown(c: &ClaimsOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Claims: `{}` [{}] ({}/{})",
            s_in(&c.entry_ref),
            epistemic_badge(c.epistemic.state),
            c.matched_claims,
            c.total_claims,
        ),
        String::new(),
    ];
    for warn in &c.warnings {
        lines.push(format!("- Warning: {}", s_in(warn)));
    }
    if c.claims.is_empty() {
        lines.push(if c.total_claims == 0 {
            "_No claims._".to_owned()
        } else {
            "_No claims match filters._".to_owned()
        });
        return lines.join("\n");
    }
    lines
        .push("| # | ID | Type | Outcome | Read | Verifier | Status | Record | Claim |".to_owned());
    lines.push("| ---: | --- | --- | --- | --- | --- | --- | --- | --- |".to_owned());
    for item in &c.claims {
        let v = &item.verification;
        let status = if v.stale {
            "stale"
        } else if v.record_id.is_some() {
            "fresh"
        } else {
            "-"
        };
        lines.push(format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            item.index,
            esc_cell(item.id.as_deref().unwrap_or("-")),
            esc_cell(item.claim_type.as_deref().unwrap_or("-")),
            esc_cell(v.outcome.as_deref().unwrap_or("unverified")),
            esc_cell(v.read.as_deref().unwrap_or("-")),
            esc_cell(v.verifier.as_deref().unwrap_or("-")),
            status,
            esc_cell(v.record_id.as_deref().unwrap_or("-")),
            esc_cell(&claim_preview(&item.claim)),
        ));
    }
    lines.join("\n")
}

pub(crate) fn summarize_claims_mcp(c: &ClaimsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {} [{}] claims={}/{}",
        c.library,
        c.entry_ref,
        ep_label(c.epistemic.state),
        c.matched_claims,
        c.total_claims,
    )];
    for warn in &c.warnings {
        lines.push(format!("warning: {warn}"));
    }
    let max_rows = if c.claims.len() > 5 { 4 } else { 5 };
    for item in c.claims.iter().take(max_rows) {
        lines.push(format_claim_line(item));
    }
    if c.claims.len() > 5 {
        lines.push(format!(
            "  ... ({} more claims in structuredContent)",
            c.claims.len() - max_rows
        ));
    }
    lines.join("\n")
}

pub(crate) fn summarize_entry_mcp(e: &EntryProjection) -> String {
    let trunc = if e.body_truncated { " [truncated]" } else { "" };
    let idx_tag = if e.from_index { " [from_index]" } else { "" };
    let preview = match &e.outline {
        Some(o) => format!(
            "outline: {} headings, {} block anchors ({} lines, {} bytes)",
            o.headings.len(),
            o.block_anchors.len(),
            o.total_lines,
            o.total_bytes
        ),
        None => first_line_preview(&e.body, 100),
    };
    let mut out = format!(
        "[{}] {} ({}, type={}) [{}]{trunc}{idx_tag}\ntitle: {} | hash: {}\n{}",
        e.library,
        e.entry_ref,
        e.path,
        e.entry_type,
        ep_label(e.epistemic.state),
        e.title,
        e.content_hash,
        preview
    );
    if !e.omitted.is_empty() {
        out.push_str(&format!("\nomitted: {}", e.omitted.join(", ")));
    }
    if let Some(mf) = &e.meta_fields {
        let keys: Vec<&str> = mf.keys().map(String::as_str).collect();
        out.push_str(&format!("\nmeta_fields: [{}]", keys.join(", ")));
    }
    for warn in &e.warnings {
        out.push_str(&format!("\nwarning: {warn}"));
    }
    out
}

pub(crate) fn summarize_entries_mcp(list: &[EntryProjection]) -> String {
    let mut lines = vec![format!("entries: {} returned", list.len())];
    let max_rows = if list.len() > 5 { 4 } else { 5 };
    for e in list.iter().take(max_rows) {
        let index_tag = if e.from_index { " [from_index]" } else { "" };
        lines.push(format!(
            "  {} [{}] ({}){} — {}",
            e.entry_ref,
            ep_label(e.epistemic.state),
            e.entry_type,
            index_tag,
            e.title
        ));
    }
    if list.len() > 5 {
        lines.push(format!(
            "  ... ({} more in structuredContent)",
            list.len() - max_rows
        ));
    }
    lines.join("\n")
}

pub(crate) fn render_entry_meta_tail_text(
    meta_tail: &[MetaRecordWithStatus],
    lines: &mut Vec<String>,
) {
    lines.push(String::new());
    lines.push(format!("meta_tail ({}):", meta_tail.len()));
    for item in meta_tail {
        let rec = &item.record;
        let status = match &item.verification_status {
            Some(VerificationStatus::Fresh) => " [FRESH]".to_owned(),
            Some(VerificationStatus::Stale { .. }) => " [STALE]".to_owned(),
            Some(VerificationStatus::Superseded { superseded_by }) => {
                format!(" [SUPERSEDED by {}]", s_in(superseded_by))
            }
            None => String::new(),
        };
        let verdict = rec
            .verdict
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map_or_else(String::new, |v| format!(" verdict={}", s_in(v)));
        lines.push(format!(
            "  - {} {} {} ({}){}{}: {}",
            s_in(&rec.id),
            rec.kind.as_str(),
            s_in(&rec.target),
            s_in(&rec.author),
            verdict,
            status,
            truncate_utf8_single_line(&rec.note, MAX_CLAIM_PREVIEW_CHARS),
        ));
    }
}
