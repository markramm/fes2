use crate::cli_args::OutputFormat;
use crate::render_artifact::{
    render_artifact_attach_text, render_artifact_slice_text, render_artifact_verify_text,
};
use crate::render_markdown::render_markdown_outcome;
use crate::render_meta::{
    format_query_hit_fields, render_meta_inline_text, render_meta_stale_diff_text,
    render_meta_text, render_neighbors_text, slice_meta_for_limit,
};
use crate::render_orient::render_orient_text;
use crate::render_queue::{
    render_commit_text, render_lease_text, render_queue_asks_text, render_queue_board_text,
    render_queue_check_ready_text, render_queue_oldest_text, render_queue_pull_next_text,
    render_queue_pulse_text, render_queue_ready_text, render_queue_retest_due_text,
    render_queue_review_queue_text, render_queue_review_text,
};
use crate::render_schema::{
    render_cache_gc_text, render_lint_text, render_migrate_text, render_schema_text,
};
use fes2_model::{EntryProjection, EpistemicState, FesError, Outcome, QueryOutcome};
use serde_json::json;

#[derive(Debug, Clone, Copy, Default)]
pub struct RenderView {
    pub hide_entry_fields: bool,
    pub tags_only: bool,
    pub meta_latest_only: bool,
    pub meta_compact: bool,
    pub meta_limit: Option<usize>,
    pub schema_compact: bool,
}

pub fn render_outcome(outcome: &Outcome, format: OutputFormat) -> String {
    render_outcome_with_view(outcome, format, RenderView::default())
}

pub fn render_outcome_with_opts(
    outcome: &Outcome,
    format: OutputFormat,
    hide_entry_fields: bool,
) -> String {
    render_outcome_with_view(
        outcome,
        format,
        RenderView {
            hide_entry_fields,
            ..RenderView::default()
        },
    )
}

pub fn render_outcome_with_view(
    outcome: &Outcome,
    format: OutputFormat,
    view: RenderView,
) -> String {
    match format {
        OutputFormat::Json => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return serde_json::to_string_pretty(&sliced).unwrap_or_else(|_| "{}".to_owned());
            }
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return render_jsonl_outcome(&sliced, view.tags_only);
            }
            render_jsonl_outcome(outcome, view.tags_only)
        }
        OutputFormat::Ids => render_ids_outcome(outcome, view.tags_only),
        OutputFormat::Yaml => {
            if let (Outcome::Meta(m), Some(lim)) = (outcome, view.meta_limit) {
                let sliced = Outcome::Meta(slice_meta_for_limit(m, lim));
                return serde_yaml::to_string(&sliced).unwrap_or_else(|_| "---\n".to_owned());
            }
            serde_yaml::to_string(outcome).unwrap_or_else(|_| "---\n".to_owned())
        }
        OutputFormat::Text => render_text_outcome(outcome, view),
        OutputFormat::Markdown => render_markdown_outcome(outcome, view),
    }
}

fn join_jsonl<T: serde::Serialize>(items: &[T]) -> String {
    items
        .iter()
        .filter_map(|item| serde_json::to_string(item).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_jsonl_outcome(outcome: &Outcome, tags_only: bool) -> String {
    match outcome {
        Outcome::Query(q) if tags_only => q
            .facets
            .get("tags")
            .into_iter()
            .flatten()
            .filter(|b| b.value != "(unset)")
            .filter_map(|b| {
                serde_json::to_string(&json!({ "tag": b.value, "count": b.count })).ok()
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Query(q) => join_jsonl(&q.hits),
        Outcome::Entries(entries) => join_jsonl(entries),
        Outcome::Neighbors(n) => join_jsonl(&n.edges),
        Outcome::Meta(m) => join_jsonl(&m.records),
        Outcome::MetaStaleDiff(m) => join_jsonl(&m.diffs),
        Outcome::QueueReady(r) => join_jsonl(&r.items),
        Outcome::QueueReviewQueue(r) => join_jsonl(&r.items),
        Outcome::QueueOldest(o) => join_jsonl(&o.items),
        Outcome::QueueRetestDue(r) => join_jsonl(&r.items),
        Outcome::QueueAsks(a) => join_jsonl(&a.items),
        Outcome::Lint(l) => join_jsonl(&l.findings),
        Outcome::ArtifactVerify(v) => join_jsonl(&v.issues),
        other @ (Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Entry(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::MetaInline(_)
        | Outcome::Schema(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_)) => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
    }
}

fn render_ids_outcome(outcome: &Outcome, tags_only: bool) -> String {
    match outcome {
        Outcome::Query(q) if tags_only => q
            .facets
            .get("tags")
            .into_iter()
            .flatten()
            .filter(|b| b.value != "(unset)")
            .map(|b| b.value.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Query(q) => q
            .hits
            .iter()
            .map(|h| h.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueReady(r) => r
            .items
            .iter()
            .map(|i| i.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueReviewQueue(r) => r
            .items
            .iter()
            .map(|i| i.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueOldest(o) => o
            .items
            .iter()
            .map(|i| i.item.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueRetestDue(r) => r
            .items
            .iter()
            .map(|i| i.item.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueAsks(a) => a
            .items
            .iter()
            .map(|i| i.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::QueueCheckReady(c) => c.entry_ref.clone(),
        Outcome::QueuePullNext(p) => p
            .item
            .as_ref()
            .map(|i| i.entry_ref.clone())
            .unwrap_or_default(),
        Outcome::QueueReview(r) => format!("{}:{}", r.kb, r.id),
        Outcome::Entry(e) => e.entry_ref.clone(),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| e.entry_ref.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Write(w) => w.entry_ref.clone(),
        Outcome::Section(s) => s.entry_ref.clone(),
        Outcome::Lease(l) => format!("{}:{}", l.kb, l.id),
        Outcome::Neighbors(n) => n
            .edges
            .iter()
            .map(|e| format!("{}:{}", e.kb, e.id))
            .collect::<Vec<_>>()
            .join("\n"),
        Outcome::Orient(o) => {
            if let Some(f) = &o.focal_entry {
                f.entry_ref.clone()
            } else {
                String::new()
            }
        }
        Outcome::Init(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::MetaInline(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_) => String::new(),
    }
}

pub fn render_error(err: &FesError, format: OutputFormat) -> String {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(&json!({ "error": err }))
            .unwrap_or_else(|_| err.to_string()),
        OutputFormat::Jsonl => {
            serde_json::to_string(&json!({ "error": err })).unwrap_or_else(|_| err.to_string())
        }
        OutputFormat::Yaml => {
            serde_yaml::to_string(&json!({ "error": err })).unwrap_or_else(|_| err.to_string())
        }
        OutputFormat::Text | OutputFormat::Ids | OutputFormat::Markdown => {
            let mut out = format!("error[{:?}]: {}", err.code, err.message);
            for v in err.violations() {
                out.push_str(&format!("\n  - {}: {}", v.field, v.message));
                if let Some(exp) = v
                    .expected
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(&format!(" (expected: {exp})"));
                }
            }
            if let Some(sug) = err.suggestion() {
                out.push_str(&format!("\n  hint: {sug}"));
            }
            if !err.did_you_mean().is_empty() {
                out.push_str(&format!("\n  options: {}", err.did_you_mean().join(", ")));
            }
            if !err.candidate_kbs().is_empty() {
                out.push_str(&format!(
                    "\n  candidate KBs: {}",
                    err.candidate_kbs().join(", ")
                ));
            }
            if !err.candidate_paths().is_empty() {
                out.push_str(&format!(
                    "\n  candidate paths: {}",
                    err.candidate_paths().join(", ")
                ));
            }
            out
        }
    }
}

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

fn render_text_outcome(outcome: &Outcome, view: RenderView) -> String {
    let hide_entry_fields = view.hide_entry_fields;
    match outcome {
        Outcome::Init(i) => format!(
            "[{}] initialized KB '{}' at {} (template={:?}, types=[{}])",
            i.library,
            i.kb,
            i.path,
            i.template,
            i.types.join(", ")
        ),
        Outcome::Orient(o) => render_orient_text(o),
        Outcome::Query(q) if view.tags_only => render_tags_text(q),
        Outcome::Query(q) => render_query_text(q),
        Outcome::Entry(e) => render_entry_text(e, hide_entry_fields),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| render_entry_text(e, hide_entry_fields))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        Outcome::Section(s) => format!(
            "[{}] {} ({}, lines {}..{}, value_hash={})\n{}",
            s.library,
            s.entry_ref,
            s.selector,
            s.start_line,
            s.end_line,
            s.value_hash,
            s.content.trim_end()
        ),
        Outcome::Write(w) => {
            let dry_tag = if w.dry_run { " (dry-run)" } else { "" };
            let mut out = format!(
                "[{}] {} -> {} [{}]{dry_tag} (changed={}, hash={})",
                w.library,
                w.entry_ref,
                w.path,
                epistemic_badge(w.epistemic_state),
                w.changed,
                w.content_hash
            );
            if let Some(diff) = &w.diff {
                out.push('\n');
                out.push_str(diff.trim_end());
            }
            for warn in &w.warnings {
                out.push_str(&format!("\n  warning: {warn}"));
            }
            out
        }
        Outcome::Meta(m) => render_meta_text(m, view),
        Outcome::MetaStaleDiff(m) => render_meta_stale_diff_text(m),
        Outcome::MetaInline(m) => render_meta_inline_text(m),
        Outcome::Neighbors(n) => render_neighbors_text(n),
        Outcome::Schema(s) => render_schema_text(s, view.schema_compact),
        Outcome::Lint(l) => render_lint_text(l),
        Outcome::Feedback(f) => format!("feedback recorded: {} ({})", f.path, f.slug),
        Outcome::QueueBoard(b) => render_queue_board_text(b),
        Outcome::QueueReady(r) => render_queue_ready_text(r),
        Outcome::QueueCheckReady(c) => render_queue_check_ready_text(c),
        Outcome::QueueReviewQueue(r) => render_queue_review_queue_text(r),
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
                let names: Vec<&str> = h.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
                format!(" unreadable=[{}]", names.join(", "))
            };
            format!(
                "[{}] KBs=[{}] entries={} cache={}{unrd}",
                h.library,
                h.kbs.join(", "),
                h.total_entries,
                h.cache_db_path
            )
        }
    }
}

fn render_sync_text(s: &fes2_model::SyncOutcome) -> String {
    let mut out = if s.entries_embedded > 0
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
    for warn in &s.warnings {
        out.push_str(&format!("\n  warning: {warn}"));
    }
    out
}

fn render_tags_text(q: &QueryOutcome) -> String {
    let unrd = if q.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = q.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] tags (entries={}, searched=[{}]){unrd}",
        q.library,
        q.total,
        q.searched.join(", ")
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
            lines.push(format!("  {}: {}", b.value, b.count));
        }
    }
    lines.join("\n")
}

fn render_query_text(q: &QueryOutcome) -> String {
    let unrd = if q.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = q.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let not_searched_tag = if q.not_searched.is_empty() {
        String::new()
    } else {
        format!(" not_searched=[{}]", q.not_searched.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] match={:?} total={} searched=[{}]{not_searched_tag}{unrd}",
        q.library,
        q.match_verdict,
        q.total,
        q.searched.join(", ")
    )];
    for h in &q.hits {
        let date_suffix = h
            .fields
            .get("date")
            .and_then(serde_json::Value::as_str)
            .map(|d| format!(" [{d}]"))
            .unwrap_or_default();
        lines.push(format!(
            "  {} [{}] ({}){} — {}",
            h.entry_ref,
            epistemic_badge(h.epistemic_state),
            h.entry_type,
            date_suffix,
            h.title
        ));
        if let Some(fields_line) = format_query_hit_fields(&h.fields) {
            lines.push(format!("    fields: {fields_line}"));
        }
        if let Some(mf) = h.meta_fields.as_ref().filter(|m| !m.is_empty()) {
            if let Some(mf_line) = format_query_hit_fields(mf) {
                lines.push(format!("    meta_fields: {mf_line}"));
            }
        }
        if let Some(snip) = &h.snippet {
            lines.push(format!("    {}", snip.replace('\n', " ")));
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
    lines.join("\n")
}

fn render_entry_text(e: &EntryProjection, hide_fields: bool) -> String {
    let index_tag = if e.from_index { " [from_index]" } else { "" };
    let mut lines = vec![
        format!(
            "[{}] {} ({}, type={}) [{}]{index_tag}",
            e.library,
            e.entry_ref,
            e.path,
            e.entry_type,
            epistemic_badge(e.epistemic.state)
        ),
        format!(
            "hash: {} | frontmatter: L{}..L{} | body: L{}..L{}",
            e.content_hash,
            e.frontmatter_lines.0,
            e.frontmatter_lines.1,
            e.body_lines.0,
            e.body_lines.1
        ),
    ];
    if !hide_fields && !e.fields.is_empty() {
        let domain_fields: Vec<String> = e
            .fields
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        if !domain_fields.is_empty() {
            lines.push(format!("fields: {}", domain_fields.join(", ")));
        }
    }
    if let Some(mf) = e.meta_fields.as_ref().filter(|m| !m.is_empty()) {
        let pairs: Vec<String> = mf.iter().map(|(k, v)| format!("{k}={v}")).collect();
        lines.push(format!("meta_fields: {}", pairs.join(", ")));
    }
    for comp in &e.epistemic.compromised_premises {
        lines.push(format!(
            "  ! compromised premise {}:{} ({:?}): {}",
            comp.kb, comp.id, comp.state, comp.reason
        ));
    }
    if !e.epistemic.contradicted_by.is_empty() {
        lines.push(format!(
            "  ! contradicted by: {}",
            e.epistemic.contradicted_by.join(", ")
        ));
    }
    for warn in &e.warnings {
        lines.push(format!("  warning: {warn}"));
    }
    lines.push(String::new());
    lines.push(e.body.trim_end().to_owned());
    if e.body_truncated {
        lines.push("[body truncated — omit --max-lines for full body]".to_owned());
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
            e.kb,
            e.candidate_kbs.join(", ")
        );
    }
    "missing".to_owned()
}
