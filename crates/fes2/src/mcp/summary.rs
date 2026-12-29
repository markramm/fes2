//! Builds the short text in an MCP response's `content[0].text` for each kind of outcome.

use crate::mcp::summary_detail::{
    summarize_lint, summarize_meta, summarize_meta_stale_diff, summarize_neighbors,
    summarize_queue_outcome, summarize_schema,
};
use crate::render::artifact::{
    summarize_artifact_attach_mcp, summarize_artifact_slice_mcp, summarize_artifact_verify_mcp,
};
use crate::render::claims::summarize_claims_mcp;
use crate::render::json::{entry_fields_hide_mask, EntryFieldsHideMask};
use crate::render::outline::{append_query_transparency_text, render_entry_outline_text};
use fes2_model::{
    CommitOutcome, EntryProjection, EpistemicState, MigrateOutcome, OrientOutcome, Outcome,
    QueryOutcome, Request, SyncOutcome, VerificationStatus, WriteOutcome,
};
use serde_json::Value;
use std::collections::BTreeMap;

#[cfg(test)]
pub(crate) fn summarize_outcome_for_mcp(outcome: &Outcome) -> String {
    summarize_outcome_with_mask(outcome, None)
}

pub(crate) fn summarize_outcome_for_mcp_for_request(req: &Request, outcome: &Outcome) -> String {
    let mask = entry_fields_hide_mask(req);
    summarize_outcome_with_mask(outcome, mask.as_ref())
}

fn summarize_outcome_with_mask(
    outcome: &Outcome,
    hide_mask: Option<&EntryFieldsHideMask>,
) -> String {
    match outcome {
        Outcome::Init(i) => format!(
            "[{}] initialized KB '{}' at {} (template={}, types=[{}])",
            i.library,
            i.kb,
            i.path,
            i.template.as_str(),
            i.types.join(", ")
        ),
        Outcome::Orient(o) => summarize_orient(o),
        Outcome::Query(q) => summarize_query(q),
        Outcome::Entry(e) => summarize_entry(e, hide_mask.is_some_and(|m| m.hides(0))),
        Outcome::Entries(list) => summarize_entries(list, hide_mask),
        Outcome::Section(s) => format!(
            "[{}] {} {} (L{}..L{}, value_hash={}, content_hash={})\n{}",
            s.library,
            s.entry_ref,
            s.selector,
            s.start_line,
            s.end_line,
            s.value_hash,
            s.content_hash,
            s.content.trim_end()
        ),
        Outcome::Write(w) => summarize_write(w),
        Outcome::Meta(m) => summarize_meta(m),
        Outcome::Claims(c) => summarize_claims_mcp(c),
        Outcome::Changes(c) => crate::render::changes::summarize_changes_mcp(c),
        Outcome::GitChanges(g) => crate::render::changes::render_git_changes_text(g),
        Outcome::MetaStaleDiff(m) => summarize_meta_stale_diff(m),
        Outcome::MetaInline(m) => format!(
            "[{}] meta inline (dry_run={}): scanned={}, updated={}, records_written={}",
            m.library, m.dry_run, m.entries_scanned, m.entries_updated, m.meta_records_written
        ),
        Outcome::Neighbors(n) => summarize_neighbors(n),
        Outcome::Schema(s) => summarize_schema(s),
        Outcome::Lint(l) => summarize_lint(l),
        Outcome::Feedback(f) => format!("feedback recorded: {} ({})", f.path, f.slug),
        Outcome::QueueBoard(_)
        | Outcome::QueueReady(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_) => summarize_queue_outcome(outcome),
        Outcome::Commit(c) => summarize_commit(c),
        Outcome::ArtifactAttach(a) => summarize_artifact_attach_mcp(a),
        Outcome::ArtifactVerify(v) => summarize_artifact_verify_mcp(v),
        Outcome::ArtifactSlice(s) => summarize_artifact_slice_mcp(s),
        Outcome::Migrate(m) => summarize_migrate(m),
        Outcome::CacheGc(c) => format!(
            "cache gc {} (dry_run={}, scanned={}, kept={}, removed_dbs={}, reclaimed_bytes={})",
            c.cache_dir, c.dry_run, c.scanned_dbs, c.kept_dbs, c.removed_dbs, c.reclaimed_bytes
        ),
        Outcome::Sync(s) => summarize_sync(s),
        Outcome::Health(h) => format!(
            "[{}] KBs=[{}] entries={} cache={}",
            h.library,
            h.kbs.join(", "),
            h.total_entries,
            h.cache_db_path
        ),
    }
}

fn summarize_write(w: &WriteOutcome) -> String {
    let mut out = format!(
        "[{}] {} -> {} [{}] changed={} dry_run={} hash={}",
        w.library,
        w.entry_ref,
        w.path,
        ep_label(w.epistemic_state),
        w.changed,
        w.dry_run,
        w.content_hash
    );
    if let Some(diff) = &w.diff {
        out.push('\n');
        out.push_str(diff.trim_end());
    }
    for warn in &w.warnings {
        out.push_str(&format!("\nwarning: {warn}"));
    }
    out
}

fn summarize_commit(c: &CommitOutcome) -> String {
    let label = c
        .commit_sha
        .as_deref()
        .unwrap_or(if c.dry_run { "dry-run" } else { "noop" });
    let mut lines = vec![format!(
        "[{}] commit {} ({} paths, repo={})",
        c.library,
        label,
        c.committed_paths.len(),
        c.repo_root
    )];
    if !c.committed_kbs.is_empty() {
        lines.push(format!("  kbs: [{}]", c.committed_kbs.join(", ")));
    }
    for path in &c.committed_paths {
        lines.push(format!("  - {path}"));
    }
    lines.join("\n")
}

fn summarize_migrate(m: &MigrateOutcome) -> String {
    if m.qualify_cross_kb_links {
        format!(
            "migrate {} -> {} (dry_run={}, entries={}, meta={}, links_qualified={}, ambiguous={}, missing={})",
            m.source,
            m.output_dir.as_deref().unwrap_or("(in-place)"),
            m.dry_run,
            m.entries_migrated,
            m.meta_records_written,
            m.links_qualified,
            m.links_ambiguous_skipped,
            m.links_missing_skipped
        )
    } else {
        format!(
            "migrate {} -> {} (dry_run={}, entries={}, meta={})",
            m.source,
            m.output_dir.as_deref().unwrap_or("(in-place)"),
            m.dry_run,
            m.entries_migrated,
            m.meta_records_written
        )
    }
}

fn summarize_sync(s: &SyncOutcome) -> String {
    let mut lines = Vec::new();
    let header = if s.entries_embedded > 0
        || s.chunks_embedded > 0
        || s.chunks_skipped > 0
        || s.chunks_pruned > 0
    {
        format!(
            "[{}] synced [{}]: indexed={}, removed={}, embedded={} entries/{} chunks (skipped={}, pruned={})",
            s.library,
            s.kbs_synced.join(", "),
            s.files_indexed,
            s.files_removed,
            s.entries_embedded,
            s.chunks_embedded,
            s.chunks_skipped,
            s.chunks_pruned
        )
    } else {
        format!(
            "[{}] synced [{}]: indexed={}, removed={}",
            s.library,
            s.kbs_synced.join(", "),
            s.files_indexed,
            s.files_removed
        )
    };
    lines.push(header);
    for warn in &s.warnings {
        lines.push(format!("  warning: {warn}"));
    }
    lines.join("\n")
}

fn summarize_orient(o: &OrientOutcome) -> String {
    if o.cold_copy {
        if let Some(focal) = &o.focal_entry {
            let mut out = crate::render::orient::format_cold_copy_prose(focal);
            if focal.body_truncated {
                let notice = match crate::render::orient::extract_truncated_budget_words(o, focal) {
                    Some(words) => format!(
                        "\n[body truncated at {words} words — increase budget_words for full body]"
                    ),
                    None => "\n[body truncated — increase budget_words for full body]".to_owned(),
                };
                out.push_str(&notice);
            }
            return out;
        }
        return String::new();
    }
    let mut lines = Vec::new();
    let prof = o
        .profile
        .as_deref()
        .map(|p| format!(" profile={p}"))
        .unwrap_or_default();
    let idx_tag = if o.from_index { " [from_index]" } else { "" };
    lines.push(format!(
        "[{}] orient:{prof} kbs={} sections={}{idx_tag}",
        o.library,
        o.kbs.len(),
        o.sections.len()
    ));
    if !o.unreadable_kbs.is_empty() {
        let names: Vec<&str> = o.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        lines.push(format!("  unreadable_kbs: {}", names.join(", ")));
    }
    if let Some(lease) = &o.lease {
        lines.push(format!(
            "  lease: {}:{} worker={} expires={} ({})",
            lease.kb,
            lease.id,
            lease.worker_id,
            lease.expires_at,
            lease.scope.label()
        ));
    }
    if !o.epistemic_counts.is_empty() {
        let ep: Vec<String> = o
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("  epistemic: {}", ep.join(", ")));
    }
    for kb in &o.kbs {
        append_orient_kb_summary(kb, &mut lines);
    }
    append_orient_focal_and_sections(o, &mut lines);
    if !o.left_out.is_empty() {
        lines.push(format!("left_out ({}):", o.left_out.len()));
        for item in &o.left_out {
            lines.push(format!(
                "  - [{}] {}: {}",
                item.section, item.id, item.reason
            ));
        }
    }
    lines.join("\n")
}

fn append_orient_kb_summary(kb: &fes2_model::KbOrientSummary, lines: &mut Vec<String>) {
    lines.push(format!("kb {} ({} entries):", kb.kb, kb.total_entries));
    if let Some(desc) = &kb.description {
        lines.push(format!("  description: {desc}"));
    }
    for (tname, tsum) in &kb.types {
        let cnt = kb.type_counts.get(tname).copied().unwrap_or(0);
        let fkeys: Vec<&str> = tsum.fields.keys().map(String::as_str).collect();
        let fields_desc = if fkeys.is_empty() {
            "(base fields only)".to_owned()
        } else {
            fkeys.join(", ")
        };
        lines.push(format!("  - {tname} ({cnt}): {fields_desc}"));
        if let Some(cl) = tsum.protocols.as_ref().and_then(|p| p.claimable.as_ref()) {
            lines.push(crate::render::schema_protocols::format_orient_claimable_line(cl));
        }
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

fn append_orient_focal_and_sections(o: &OrientOutcome, lines: &mut Vec<String>) {
    if let Some(focal) = &o.focal_entry {
        let idx_tag = if focal.from_index {
            " [from_index]"
        } else {
            ""
        };
        lines.push(format!(
            "=== Focal: {} [{}] ({}, type={}){} ===",
            focal.entry_ref,
            ep_label(focal.epistemic.state),
            focal.path,
            focal.entry_type,
            idx_tag
        ));
        lines.push(format_entry_hashes_line(focal));
        if let Some(fline) = format_domain_fields_inline(&focal.fields) {
            lines.push(format!("fields: {fline}"));
        }
        if !focal.body.trim().is_empty() {
            lines.push(focal.body.trim_end().to_owned());
        }
        if focal.body_truncated {
            let notice = match crate::render::orient::extract_truncated_budget_words(o, focal) {
                Some(words) => format!(
                    "[body truncated at {words} words — increase budget_words for full body]"
                ),
                None => "[body truncated — increase budget_words for full body]".to_owned(),
            };
            lines.push(notice);
        }
        append_orient_meta_tail(&focal.meta_tail, &focal.meta_tail_omitted, lines);
    }
    for (sec_name, hits) in &o.sections {
        lines.push(format!("--- {sec_name} ({}) ---", hits.len()));
        for h in hits {
            lines.push(format!(
                "  - {} [{}] ({}) [hash={}] — {}",
                h.entry_ref,
                ep_label(h.epistemic_state),
                h.entry_type,
                h.content_hash,
                h.title
            ));
            if let Some(fline) = format_domain_fields_inline(&h.fields) {
                lines.push(format!("    fields: {fline}"));
            }
            if let Some(snip) = &h.snippet {
                let single = snip.split_whitespace().collect::<Vec<_>>().join(" ");
                if !single.is_empty() {
                    lines.push(format!("    {single}"));
                }
            }
        }
    }
}

fn append_orient_meta_tail(
    meta_tail: &[fes2_model::MetaRecordWithStatus],
    omitted: &BTreeMap<String, usize>,
    lines: &mut Vec<String>,
) {
    if meta_tail.is_empty() && omitted.is_empty() {
        return;
    }
    lines.push(format!("--- meta_tail ({}) ---", meta_tail.len()));
    for item in meta_tail {
        let status = match &item.verification_status {
            Some(VerificationStatus::Fresh) => " [FRESH]".to_owned(),
            Some(VerificationStatus::Stale { .. }) => " [STALE]".to_owned(),
            Some(VerificationStatus::Superseded { superseded_by }) => {
                format!(" [SUPERSEDED by {superseded_by}]")
            }
            None => String::new(),
        };
        let verdict = item
            .record
            .verdict
            .as_deref()
            .filter(|v| !v.is_empty())
            .map(|v| format!(" verdict={v}"))
            .unwrap_or_default();
        lines.push(format!(
            "  - {} {} {} ({}){}{}: {}",
            item.record.id,
            item.record.kind.as_str(),
            item.record.target,
            item.record.author,
            verdict,
            status,
            item.record.note
        ));
    }
    if !omitted.is_empty() {
        let parts: Vec<String> = omitted.iter().map(|(k, v)| format!("{k}={v}")).collect();
        lines.push(format!("  omitted_older: {}", parts.join(", ")));
    }
}

fn summarize_query(q: &QueryOutcome) -> String {
    let mut header = format!(
        "[{}] match={} total={} showing={} searched=[{}]",
        q.library,
        q.match_verdict.as_str(),
        q.total,
        q.hits.len(),
        q.searched.join(", ")
    );
    if !q.not_searched.is_empty() {
        header.push_str(&format!(" not_searched=[{}]", q.not_searched.join(", ")));
    }
    if !q.unreadable_kbs.is_empty() {
        let names: Vec<&str> = q.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        header.push_str(&format!(" unreadable=[{}]", names.join(", ")));
    }
    let mut lines = vec![header];
    for h in &q.hits {
        let score_tag = h
            .score
            .map(|s| format!(" score={s:.3}"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} [{}] ({}){score_tag} — {}",
            h.entry_ref,
            ep_label(h.epistemic_state),
            h.entry_type,
            h.title
        ));
        if let Some(fline) = format_domain_fields_inline(&h.fields) {
            lines.push(format!("    fields: {fline}"));
        }
        if let Some(mf) = h.meta_fields.as_ref().filter(|m| !m.is_empty()) {
            lines.push(format!("    meta_fields: {}", format_all_fields_inline(mf)));
        }
        if let Some(snip) = &h.snippet {
            let clean = snip.split_whitespace().collect::<Vec<_>>().join(" ");
            if !clean.is_empty() {
                lines.push(format!("    {clean}"));
            }
        }
    }
    for (field, buckets) in &q.facets {
        let parts: Vec<String> = buckets
            .iter()
            .map(|b| format!("{}={}", b.value, b.count))
            .collect();
        lines.push(format!("facets[{field}]: {}", parts.join(", ")));
    }
    for (key, agg) in &q.aggregations {
        lines.push(format!(
            "agg[{key}]: sum={:.2} avg={:.2} min={:.2} max={:.2} (n={}, entries={})",
            agg.sum, agg.avg, agg.min, agg.max, agg.count, agg.entry_count
        ));
    }
    append_query_transparency_text(&mut lines, q);
    lines.join("\n")
}

fn summarize_entry(e: &EntryProjection, hide_fields: bool) -> String {
    let trunc = if e.body_truncated { " [truncated]" } else { "" };
    let idx_tag = if e.from_index { " [from_index]" } else { "" };
    let mut lines = vec![
        format!(
            "[{}] {} ({}, type={}) [{}]{trunc}{idx_tag}",
            e.library,
            e.entry_ref,
            e.path,
            e.entry_type,
            ep_label(e.epistemic.state)
        ),
        format_entry_hashes_line(e),
    ];
    if !hide_fields {
        if let Some(fline) = format_domain_fields_inline(&e.fields) {
            lines.push(format!("fields: {fline}"));
        }
    }
    if let Some(mf) = e.meta_fields.as_ref().filter(|m| !m.is_empty()) {
        lines.push(format!("meta_fields: {}", format_all_fields_inline(mf)));
    }
    if !e.omitted.is_empty() {
        lines.push(format!("omitted: {}", e.omitted.join(", ")));
    }
    for comp in &e.epistemic.compromised_premises {
        lines.push(format!(
            "compromised_premise: {}:{} ({}): {}",
            comp.kb,
            comp.id,
            comp.state.as_str(),
            comp.reason
        ));
    }
    if !e.epistemic.contradicted_by.is_empty() {
        lines.push(format!(
            "contradicted_by: {}",
            e.epistemic.contradicted_by.join(", ")
        ));
    }
    for warn in &e.warnings {
        lines.push(format!("warning: {warn}"));
    }
    if let Some(outline) = &e.outline {
        render_entry_outline_text(&mut lines, outline);
    } else if !e.body.trim().is_empty() {
        lines.push(e.body.trim().to_owned());
        if e.body_truncated {
            lines.push("[body truncated — omit max_body_lines for full body]".to_owned());
        }
    }
    if !e.meta_tail.is_empty() {
        crate::render::claims::render_entry_meta_tail_text(&e.meta_tail, &mut lines);
    }
    lines.join("\n")
}

fn summarize_entries(list: &[EntryProjection], hide_mask: Option<&EntryFieldsHideMask>) -> String {
    if list.is_empty() {
        return "entries: 0 returned".to_owned();
    }
    list.iter()
        .enumerate()
        .map(|(idx, e)| summarize_entry(e, hide_mask.is_some_and(|m| m.hides(idx))))
        .collect::<Vec<_>>()
        .join("\n---\n")
}

fn format_entry_hashes_line(e: &EntryProjection) -> String {
    let mut parts = vec![
        format!("title: {}", e.title),
        format!("hash: {}", e.content_hash),
    ];
    if !e.frontmatter_hash.is_empty() {
        parts.push(format!("fm_hash: {}", e.frontmatter_hash));
    }
    if !e.body_hash.is_empty() {
        parts.push(format!("body_hash: {}", e.body_hash));
    }
    parts.join(" | ")
}

fn format_domain_fields_inline(fields: &BTreeMap<String, Value>) -> Option<String> {
    let pairs: Vec<String> = fields
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
        .map(|(k, v)| format!("{k}={}", format_compact_val(v)))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join(", "))
}

fn format_all_fields_inline(fields: &BTreeMap<String, Value>) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={}", format_compact_val(v)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_compact_val(val: &Value) -> String {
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
            let parts: Vec<String> = items.iter().map(format_compact_val).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(_) => val.to_string(),
    }
}

pub(crate) fn ep_label(state: EpistemicState) -> &'static str {
    match state {
        EpistemicState::Verified => "verified",
        EpistemicState::Supported => "supported",
        EpistemicState::Unverified => "unverified",
        EpistemicState::Stale => "stale",
        EpistemicState::Contested => "contested",
        EpistemicState::Refuted => "refuted",
        EpistemicState::Compromised => "compromised",
    }
}
