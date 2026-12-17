use crate::render::epistemic_badge;
use fes2_model::{OrientOutcome, VerificationStatus};

pub(crate) fn render_orient_text(o: &OrientOutcome) -> String {
    if o.cold_copy {
        if let Some(focal) = &o.focal_entry {
            let mut out = focal.body.trim().to_owned();
            if focal.body_truncated {
                out.push_str("\n[body truncated — increase --budget for full body]");
            }
            return out;
        }
        return String::new();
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
    if !o.left_out.is_empty() {
        lines.push(format!("\nleft_out: {} item(s)", o.left_out.len()));
    }
    lines.join("\n")
}

fn render_orient_kb_summary(kb: &fes2_model::KbOrientSummary, lines: &mut Vec<String>) {
    lines.push(format!("kb: {} ({} entries)", kb.kb, kb.total_entries));
    if let Some(desc) = &kb.description {
        lines.push(format!("  description: {desc}"));
    }
    lines.push("  schema_types:".to_owned());
    for (tname, tsum) in &kb.types {
        let cnt = kb.type_counts.get(tname).copied().unwrap_or(0);
        let f_list: Vec<String> = tsum
            .fields
            .iter()
            .map(|(fk, fv)| format!("{fk}:{fv}"))
            .collect();
        let fields_str = if f_list.is_empty() {
            "(base fields only)".to_owned()
        } else {
            f_list.join(", ")
        };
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
            if let Some(snip) = &h.snippet {
                for sline in snip.lines() {
                    lines.push(format!("    {sline}"));
                }
            }
        }
    }
}

fn render_focal_meta_tail(
    meta_tail: &[fes2_model::MetaRecordWithStatus],
    omitted: &std::collections::BTreeMap<String, usize>,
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
