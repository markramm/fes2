//! Plain-text rendering of each outcome, for a person at a terminal.

use super::{join_s_in, RenderView};
use crate::render::artifact::{
    render_artifact_attach_text, render_artifact_slice_text, render_artifact_verify_text,
};
use crate::render::claims::{render_claims_text, render_entry_meta_tail_text};
use crate::render::meta::{
    format_query_hit_fields, render_meta_inline_text, render_meta_stale_diff_text,
    render_meta_text, render_neighbors_text,
};
use crate::render::orient::render_orient_text;
use crate::render::outline::{
    append_query_transparency_text, graph_truncated_note, hit_model_truncation_tag,
    render_entry_outline_text,
};
use crate::render::queue::{
    render_commit_text, render_lease_text, render_queue_asks_text, render_queue_board_text_styled,
    render_queue_check_ready_text, render_queue_oldest_text, render_queue_pull_next_text,
    render_queue_pulse_text, render_queue_ready_text_styled, render_queue_retest_due_text,
    render_queue_review_queue_text_styled, render_queue_review_text,
};
use crate::render::reports::{render_cache_gc_text, render_lint_text, render_migrate_text};
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::schema::render_schema_text;
use crate::render::style::{style_bold, style_dim, styled_epistemic_badge};
use fes2_model::{EntryProjection, EpistemicState, Outcome, QueryOutcome};

pub(crate) fn epistemic_badge(state: EpistemicState) -> &'static str {
    match state {
        EpistemicState::Verified => "verified",
        EpistemicState::Supported => "supported",
        EpistemicState::Unverified => "unverified",
        EpistemicState::Stale => "STALE",
        EpistemicState::Contested => "CONTESTED",
        EpistemicState::Refuted => "REFUTED",
        EpistemicState::Compromised => "COMPROMISED",
    }
}

pub(crate) fn render_text_outcome(outcome: &Outcome, view: RenderView) -> String {
    match outcome {
        Outcome::Init(i) => format!(
            "[{}] initialized KB '{}' at {} (template={}, types=[{}])",
            s_in(&i.library),
            s_in(&i.kb),
            s_in(&i.path),
            i.template.as_str(),
            join_s_in(&i.types)
        ),
        Outcome::Orient(o) => render_orient_text(o, view),
        Outcome::Query(q) if view.tags_only => render_tags_text(q),
        Outcome::Query(q) => render_query_text(q, view),
        Outcome::Entry(e) => render_entry_text(e, view),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| render_entry_text(e, view))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        Outcome::Section(s) => render_section_text(s, view),
        Outcome::Write(w) => render_write_text(w, view),
        Outcome::Meta(m) => render_meta_text(m, view),
        Outcome::Claims(c) => render_claims_text(c),
        Outcome::Changes(c) => crate::render::changes::render_changes_text(c),
        Outcome::GitChanges(g) => crate::render::changes::render_git_changes_text(g),
        Outcome::MetaStaleDiff(m) => render_meta_stale_diff_text(m),
        Outcome::MetaInline(m) => render_meta_inline_text(m),
        Outcome::Neighbors(n) => render_neighbors_text(n),
        Outcome::Schema(s) => render_schema_text(s, view.schema_compact),
        Outcome::Lint(l) => render_lint_text(l),
        Outcome::Feedback(f) => format!("feedback recorded: {} ({})", s_in(&f.path), s_in(&f.slug)),
        Outcome::QueueBoard(b) => render_queue_board_text_styled(b, view.color),
        Outcome::QueueReady(r) => render_queue_ready_text_styled(r, view.color),
        Outcome::QueueCheckReady(c) => render_queue_check_ready_text(c),
        Outcome::QueueReviewQueue(r) => render_queue_review_queue_text_styled(r, view.color),
        Outcome::QueueOldest(o) => render_queue_oldest_text(o),
        Outcome::QueueRetestDue(r) => render_queue_retest_due_text(r),
        Outcome::QueueAsks(a) => render_queue_asks_text(a),
        Outcome::QueuePullNext(p) => render_queue_pull_next_text(p),
        Outcome::QueueReview(r) => render_queue_review_text(r),
        Outcome::Lease(l) => render_lease_text(l),
        Outcome::QueuePulse(p) => render_queue_pulse_text(p),
        Outcome::Commit(c) => render_commit_text(c),
        Outcome::ArtifactAttach(a) => render_artifact_attach_text(a),
        Outcome::ArtifactVerify(v) => render_artifact_verify_text(v),
        Outcome::ArtifactSlice(s) => render_artifact_slice_text(s),
        Outcome::Migrate(m) => render_migrate_text(m),
        Outcome::CacheGc(c) => render_cache_gc_text(c),
        Outcome::Sync(s) => render_sync_text(s),
        Outcome::Health(h) => {
            let unrd = if h.unreadable_kbs.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = h.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
                format!(" unreadable=[{}]", names.join(", "))
            };
            format!(
                "[{}] KBs=[{}] entries={} cache={}{unrd}",
                s_in(&h.library),
                join_s_in(&h.kbs),
                h.total_entries,
                s_in(&h.cache_db_path)
            )
        }
    }
}

fn render_section_text(s: &fes2_model::SectionOutcome, view: RenderView) -> String {
    let show_meta = !view.terminal.is_tty || view.verbose;
    let header = if show_meta {
        format!(
            "[{}] {} ({}, lines {}..{}, value_hash={})",
            s_in(&s.library),
            s_in(&s.entry_ref),
            s_in(&s.selector),
            s.start_line,
            s.end_line,
            s_in(&s.value_hash)
        )
    } else {
        format!(
            "{} ({})",
            style_bold(&s_in(&s.entry_ref), view.color),
            s_in(&s.selector)
        )
    };
    format!("{header}\n{}", s_ml(s.content.trim_end()))
}

fn render_write_text(w: &fes2_model::WriteOutcome, view: RenderView) -> String {
    let dry_tag = if w.dry_run { " (dry-run)" } else { "" };
    let badge = styled_epistemic_badge(w.epistemic_state, view.color);
    let show_hash = !view.terminal.is_tty || view.verbose;
    let mut out = if show_hash {
        format!(
            "[{}] {} -> {} [{badge}]{dry_tag} (changed={}, hash={})",
            s_in(&w.library),
            s_in(&w.entry_ref),
            s_in(&w.path),
            w.changed,
            s_in(&w.content_hash)
        )
    } else {
        format!(
            "[{}] {} -> {} [{badge}]{dry_tag} (changed={})",
            s_in(&w.library),
            style_bold(&s_in(&w.entry_ref), view.color),
            s_in(&w.path),
            w.changed
        )
    };
    if let Some(diff) = &w.diff {
        out.push('\n');
        out.push_str(&s_ml(diff.trim_end()));
    }
    if !w.link_rewrites.is_empty() {
        let verb = if w.dry_run {
            "would rewrite"
        } else {
            "rewrote"
        };
        out.push_str(&format!("\n  {verb} {} link(s):", w.link_rewrites.len()));
        for rw in &w.link_rewrites {
            out.push_str(&format!(
                "\n    {}:{} L{}: {} -> {}",
                s_in(&rw.kb),
                s_in(&rw.path),
                rw.line,
                s_in(&rw.from),
                s_in(&rw.to)
            ));
        }
    }
    for warn in &w.warnings {
        out.push_str(&format!("\n  warning: {}", s_in(warn)));
    }
    out
}

fn render_sync_text(s: &fes2_model::SyncOutcome) -> String {
    let mut out = if s.entries_embedded > 0
        || s.chunks_embedded > 0
        || s.chunks_skipped > 0
        || s.chunks_pruned > 0
    {
        format!(
            "[{}] synced [{}]: indexed={}, removed={}, embedded={} entries/{} chunks (skipped={}, pruned={})",
            s_in(&s.library),
            join_s_in(&s.kbs_synced),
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
            s_in(&s.library),
            join_s_in(&s.kbs_synced),
            s.files_indexed,
            s.files_removed
        )
    };
    for warn in &s.warnings {
        out.push_str(&format!("\n  warning: {}", s_in(warn)));
    }
    out
}

fn render_tags_text(q: &QueryOutcome) -> String {
    let unrd = if q.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = q.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] tags (entries={}, searched=[{}]){unrd}",
        s_in(&q.library),
        q.total,
        join_s_in(&q.searched)
    )];
    let buckets: Vec<_> = q
        .facets
        .get("tags")
        .into_iter()
        .flatten()
        .filter(|b| b.value != "(unset)")
        .collect();
    if buckets.is_empty() {
        lines.push("  (no tags)".to_owned());
    } else {
        for b in buckets {
            lines.push(format!("  {}: {}", s_in(&b.value), b.count));
        }
    }
    lines.extend(graph_truncated_note(q.graph_truncated));
    lines.join("\n")
}

fn render_query_text(q: &QueryOutcome, view: RenderView) -> String {
    let terminal = view.terminal;
    let color = view.color;
    let unrd = if q.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = q.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let not_searched_tag = if q.not_searched.is_empty() {
        String::new()
    } else {
        let ns: Vec<String> = q.not_searched.iter().map(|s| s_in(s)).collect();
        format!(" not_searched=[{}]", ns.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] match={} total={} searched=[{}]{not_searched_tag}{unrd}",
        s_in(&q.library),
        q.match_verdict.as_str(),
        q.total,
        q.searched
            .iter()
            .map(|s| s_in(s))
            .collect::<Vec<_>>()
            .join(", ")
    )];
    for h in &q.hits {
        let date_suffix = h
            .fields
            .get("date")
            .and_then(serde_json::Value::as_str)
            .map(|d| format!(" [{}]", s_in(d)))
            .unwrap_or_default();
        lines.push(format!(
            "  {} [{}] ({}){}{} — {}",
            style_bold(&s_in(&h.entry_ref), color),
            styled_epistemic_badge(h.epistemic_state, color),
            s_in(&h.entry_type),
            date_suffix,
            hit_model_truncation_tag(h),
            s_in(&h.title)
        ));
        if let Some(fields_line) = format_query_hit_fields(&h.fields, terminal) {
            lines.push(format!("    fields: {fields_line}"));
        }
        if let Some(mf) = h.meta_fields.as_ref().filter(|m| !m.is_empty()) {
            if let Some(mf_line) = format_query_hit_fields(mf, terminal) {
                lines.push(format!("    meta_fields: {mf_line}"));
            }
        }
        if let Some(snip) = &h.snippet {
            lines.push(format!("    {}", s_in(&snip.replace('\n', " "))));
        }
    }
    for (field, buckets) in &q.facets {
        let parts: Vec<String> = buckets
            .iter()
            .map(|b| format!("{}={}", s_in(&b.value), b.count))
            .collect();
        lines.push(format!("facets[{}]: {}", s_in(field), parts.join(", ")));
    }
    for (key, agg) in &q.aggregations {
        lines.push(format!(
            "agg[{}]: sum={:.2} avg={:.2} min={:.2} max={:.2} (n={}, entries={})",
            s_in(key),
            agg.sum,
            agg.avg,
            agg.min,
            agg.max,
            agg.count,
            agg.entry_count
        ));
    }
    append_query_transparency_text(&mut lines, q);
    lines.join("\n")
}

fn render_entry_text(e: &EntryProjection, view: RenderView) -> String {
    let hide_fields = view.hide_entry_fields;
    let projected_fields = view.projected_fields;
    let color = view.color;
    let show_hashes = !view.terminal.is_tty || view.verbose;
    let index_tag = if e.from_index { " [from_index]" } else { "" };
    let badge = styled_epistemic_badge(e.epistemic.state, color);
    let mut lines = Vec::new();
    if view.terminal.is_tty && !view.verbose {
        let heading = if e.title.trim().is_empty() {
            style_bold(&s_in(&e.entry_ref), color)
        } else {
            format!(
                "{}  {}",
                style_bold(&s_in(&e.title), color),
                style_dim(&s_in(&e.entry_ref), color)
            )
        };
        lines.push(format!(
            "{heading} ({}) [{badge}]{index_tag}",
            s_in(&e.entry_type)
        ));
    } else {
        lines.push(format!(
            "[{}] {} ({}, type={}) [{badge}]{index_tag}",
            s_in(&e.library),
            s_in(&e.entry_ref),
            s_in(&e.path),
            s_in(&e.entry_type),
        ));
    }
    if show_hashes {
        lines.push(format!(
            "hash: {} | frontmatter: L{}..L{} | body: L{}..L{}",
            s_in(&e.content_hash),
            e.frontmatter_lines.0,
            e.frontmatter_lines.1,
            e.body_lines.0,
            e.body_lines.1
        ));
    }
    if !hide_fields && !e.fields.is_empty() {
        let domain_fields: Vec<String> = e
            .fields
            .iter()
            .filter(|(k, _)| projected_fields || !matches!(k.as_str(), "id" | "title" | "type"))
            .map(|(k, v)| format!("{}={}", s_in(k), s_in(&v.to_string())))
            .collect();
        if !domain_fields.is_empty() {
            lines.push(format!("fields: {}", domain_fields.join(", ")));
        }
    }
    if !e.omitted.is_empty() {
        lines.push(format!("omitted: {}", join_s_in(&e.omitted)));
    }
    if let Some(mf) = e.meta_fields.as_ref().filter(|m| !m.is_empty()) {
        let pairs: Vec<String> = mf
            .iter()
            .map(|(k, v)| format!("{}={}", s_in(k), s_in(&v.to_string())))
            .collect();
        lines.push(format!("meta_fields: {}", pairs.join(", ")));
    }
    for comp in &e.epistemic.compromised_premises {
        lines.push(format!(
            "  ! compromised premise {}:{} ({}): {}",
            s_in(&comp.kb),
            s_in(&comp.id),
            comp.state.as_str(),
            s_in(&comp.reason)
        ));
    }
    if !e.epistemic.contradicted_by.is_empty() {
        let contra: Vec<String> = e
            .epistemic
            .contradicted_by
            .iter()
            .map(|s| s_in(s))
            .collect();
        lines.push(format!("  ! contradicted by: {}", contra.join(", ")));
    }
    for warn in &e.warnings {
        lines.push(format!("  warning: {}", s_in(warn)));
    }
    if let Some(outline) = &e.outline {
        render_entry_outline_text(&mut lines, outline);
    } else {
        lines.push(String::new());
        lines.push(s_ml(e.body.trim_end()));
        if e.body_truncated {
            lines.push("[body truncated — omit --max-lines for full body]".to_owned());
        }
    }
    if !e.meta_tail.is_empty() {
        render_entry_meta_tail_text(&e.meta_tail, &mut lines);
    }
    lines.join("\n")
}

pub(crate) fn format_neighbor_status(e: &fes2_model::NeighborEdge) -> String {
    if let Some(state) = e.epistemic_state {
        return epistemic_badge(state).to_owned();
    }
    if !e.resolved && !e.candidate_kbs.is_empty() {
        return format!(
            "missing in {}; exists in {}",
            s_in(&e.kb),
            join_s_in(&e.candidate_kbs)
        );
    }
    "missing".to_owned()
}
