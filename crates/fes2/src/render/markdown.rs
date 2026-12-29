//! Markdown output: sends each outcome to its renderer, and holds the renderers for health,
//! writes, queries, entries and orient. `esc_cell` escapes text for a table cell.

use crate::render::artifact::{
    render_artifact_attach_markdown, render_artifact_slice_markdown,
    render_artifact_verify_markdown,
};
use crate::render::claims::render_claims_markdown;
use crate::render::markdown_ops::{
    render_lint_markdown, render_migrate_markdown, render_neighbors_markdown,
    render_schema_markdown, render_sync_markdown, render_tags_markdown,
};
use crate::render::markdown_queue::{
    append_warning_bullets, format_lease_bullet, render_lease_markdown, render_queue_asks_markdown,
    render_queue_board_markdown, render_queue_check_ready_markdown, render_queue_oldest_markdown,
    render_queue_pull_next_markdown, render_queue_pulse_markdown, render_queue_ready_markdown,
    render_queue_retest_due_markdown, render_queue_review_markdown,
    render_queue_review_queue_markdown,
};
use crate::render::meta::{
    render_meta_inline_markdown, render_meta_markdown, render_meta_stale_diff_markdown,
};
use crate::render::outline::{append_query_transparency_markdown, render_entry_outline_markdown};
use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render::RenderView;
use fes2_model::{
    EntryProjection, EpistemicState, LeftOutItem, MetaRecordWithStatus, OrientOutcome, Outcome,
    QueryOutcome, VerificationStatus,
};
use std::collections::BTreeMap;

const MAX_LEFT_OUT_MARKDOWN_ITEMS: usize = 15;

pub(crate) fn render_markdown_outcome(outcome: &Outcome, view: RenderView) -> String {
    let hide_entry_fields = view.hide_entry_fields;
    match outcome {
        Outcome::Query(q) if view.tags_only => render_tags_markdown(q),
        Outcome::Query(q) => render_query_markdown(q),
        Outcome::Entry(e) => render_entry_markdown(e, hide_entry_fields, view.projected_fields),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| render_entry_markdown(e, hide_entry_fields, view.projected_fields))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        Outcome::Orient(o) => render_orient_markdown(o),
        Outcome::Neighbors(n) => render_neighbors_markdown(n),
        Outcome::Meta(m) => render_meta_markdown(m, view),
        Outcome::Claims(c) => render_claims_markdown(c),
        Outcome::Changes(c) => crate::render::changes::render_changes_markdown(c),
        Outcome::GitChanges(g) => crate::render::changes::render_git_changes_markdown(g),
        Outcome::MetaStaleDiff(m) => render_meta_stale_diff_markdown(m),
        Outcome::MetaInline(m) => render_meta_inline_markdown(m),
        Outcome::Lint(l) => render_lint_markdown(l),
        Outcome::Schema(s) => render_schema_markdown(s),
        Outcome::Init(i) => {
            let types: Vec<String> = i.types.iter().map(|t| s_in(t)).collect();
            format!(
                "## Initialized `{}`\n\n- Path: `{}`\n- Template: `{}`\n- Types: `{}`",
                s_in(&i.kb),
                s_in(&i.path),
                i.template.as_str(),
                types.join("`, `")
            )
        }
        Outcome::Section(s) => format!(
            "## {} (`{}`)\n\n- Lines: {}..{}\n- `value_hash`: `{}`\n\n{}",
            s_in(&s.entry_ref),
            s_in(&s.selector),
            s.start_line,
            s.end_line,
            s_in(&s.value_hash),
            s_ml(s.content.trim_end())
        ),
        Outcome::Write(w) => render_write_markdown(w),
        Outcome::Feedback(f) => format!(
            "- Feedback recorded: `{}` (`{}`)",
            s_in(&f.path),
            s_in(&f.slug)
        ),
        Outcome::Sync(s) => render_sync_markdown(s),
        Outcome::Health(h) => render_health_markdown(h),
        Outcome::Commit(c) => {
            let sha = s_in(
                c.commit_sha
                    .as_deref()
                    .unwrap_or(if c.dry_run { "dry-run" } else { "noop" }),
            );
            let paths: Vec<String> = c.committed_paths.iter().map(|p| s_in(p)).collect();
            format!(
                "- Commit `{sha}` ({} paths): {}",
                c.committed_paths.len(),
                paths.join(", ")
            )
        }
        Outcome::ArtifactAttach(a) => render_artifact_attach_markdown(a),
        Outcome::ArtifactVerify(v) => render_artifact_verify_markdown(v),
        Outcome::ArtifactSlice(s) => render_artifact_slice_markdown(s),
        Outcome::Migrate(m) => render_migrate_markdown(m),
        Outcome::CacheGc(c) => format!(
            "## Cache GC (`{}`)\n\n- Dry run: `{}`\n- Scanned DBs: {}\n- Kept DBs: {}\n- Removed DBs: {} ({} files)\n- Reclaimed bytes: {}",
            s_in(&c.cache_dir),
            c.dry_run,
            c.scanned_dbs,
            c.kept_dbs,
            c.removed_dbs,
            c.removed_files,
            c.reclaimed_bytes
        ),
        Outcome::QueueBoard(b) => render_queue_board_markdown(b),
        Outcome::QueueReady(r) => render_queue_ready_markdown(r),
        Outcome::QueueCheckReady(c) => render_queue_check_ready_markdown(c),
        Outcome::QueueReviewQueue(r) => render_queue_review_queue_markdown(r),
        Outcome::QueueOldest(o) => render_queue_oldest_markdown(o),
        Outcome::QueueRetestDue(r) => render_queue_retest_due_markdown(r),
        Outcome::QueueAsks(a) => render_queue_asks_markdown(a),
        Outcome::QueuePullNext(p) => render_queue_pull_next_markdown(p),
        Outcome::QueueReview(r) => render_queue_review_markdown(r),
        Outcome::Lease(l) => render_lease_markdown(l),
        Outcome::QueuePulse(p) => render_queue_pulse_markdown(p),
    }
}

fn render_health_markdown(h: &fes2_model::HealthOutcome) -> String {
    let kbs: Vec<String> = h.kbs.iter().map(|k| s_in(k)).collect();
    let mut out = format!(
        "## Library Health: `{}`\n\n- KBs: `{}`\n- Entries: {}\n- Cache: `{}`",
        s_in(&h.library),
        kbs.join("`, `"),
        h.total_entries,
        s_in(&h.cache_db_path)
    );
    if !h.unreadable_kbs.is_empty() {
        let unrd: Vec<String> = h
            .unreadable_kbs
            .iter()
            .map(|u| format!("`{}`", s_in(&u.kb)))
            .collect();
        out.push_str(&format!("\n- Unreadable KBs: {}", unrd.join(", ")));
    }
    out
}

fn render_write_markdown(w: &fes2_model::WriteOutcome) -> String {
    let dry_tag = if w.dry_run { " (dry-run)" } else { "" };
    let mut out = format!(
        "- **{}** (`{}`) [{}]{dry_tag} changed=`{}` hash=`{}`",
        s_in(&w.entry_ref),
        s_in(&w.path),
        ep_badge(w.epistemic_state),
        w.changed,
        s_in(&w.content_hash)
    );
    if let Some(diff) = &w.diff {
        out.push_str("\n\n```diff\n");
        out.push_str(&s_ml(diff.trim_end()));
        out.push_str("\n```");
    }
    for warn in &w.warnings {
        out.push_str(&format!("\n- Warning: {}", s_in(warn)));
    }
    out
}

fn render_query_markdown(q: &QueryOutcome) -> String {
    let not_searched_tag = if q.not_searched.is_empty() {
        String::new()
    } else {
        let ns: Vec<String> = q.not_searched.iter().map(|s| s_in(s)).collect();
        format!(" | Not searched: {}", ns.join(", "))
    };
    let unreadable_tag = if q.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let unrd: Vec<String> = q
            .unreadable_kbs
            .iter()
            .map(|u| format!("`{}`", s_in(&u.kb)))
            .collect();
        format!(" | Unreadable: {}", unrd.join(", "))
    };
    let searched: Vec<String> = q.searched.iter().map(|s| s_in(s)).collect();
    let mut lines = vec![
        format!("## Query Results (`{}`)", s_in(&q.library)),
        String::new(),
        format!(
            "- Match: `{}` | Total: {} | Searched: {}{not_searched_tag}{unreadable_tag}",
            q.match_verdict.as_str(),
            q.total,
            searched.join(", ")
        ),
    ];
    append_query_transparency_markdown(&mut lines, q);
    if !q.hits.is_empty() {
        lines.push(String::new());
        let has_date = q.hits.iter().any(|h| h.fields.contains_key("date"));
        if has_date {
            lines.push("| Ref | Type | Date | Epistemic | Title | Path |".to_owned());
            lines.push("| --- | --- | --- | --- | --- | --- |".to_owned());
        } else {
            lines.push("| Ref | Type | Epistemic | Title | Path |".to_owned());
            lines.push("| --- | --- | --- | --- | --- |".to_owned());
        }
        for h in &q.hits {
            let title_text = if h.body_truncated_by_model {
                format!("{} [body_truncated_by_model]", h.title)
            } else {
                h.title.clone()
            };
            if has_date {
                let date_str = h
                    .fields
                    .get("date")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("-");
                lines.push(format!(
                    "| `{}` | {} | {} | {} | {} | `{}` |",
                    esc_cell(&h.entry_ref),
                    esc_cell(&h.entry_type),
                    esc_cell(date_str),
                    ep_badge(h.epistemic_state),
                    esc_cell(&title_text),
                    esc_cell(&h.path)
                ));
            } else {
                lines.push(format!(
                    "| `{}` | {} | {} | {} | `{}` |",
                    esc_cell(&h.entry_ref),
                    esc_cell(&h.entry_type),
                    ep_badge(h.epistemic_state),
                    esc_cell(&title_text),
                    esc_cell(&h.path)
                ));
            }
        }
    }
    for (field, buckets) in &q.facets {
        lines.push(String::new());
        lines.push(format!("### Facet: `{}`", s_in(field)));
        lines.push(String::new());
        lines.push(format!("| {} | Count |", esc_cell(field)));
        lines.push("| --- | ---: |".to_owned());
        for b in buckets {
            lines.push(format!("| {} | {} |", esc_cell(&b.value), b.count));
        }
    }
    for (key, agg) in &q.aggregations {
        lines.push(String::new());
        lines.push(format!(
            "- Aggregation `{}`: sum={:.2}, avg={:.2}, min={:.2}, max={:.2} (n={}, entries={})",
            s_in(key),
            agg.sum,
            agg.avg,
            agg.min,
            agg.max,
            agg.count,
            agg.entry_count
        ));
    }
    lines.join("\n")
}

fn render_entry_markdown(e: &EntryProjection, hide_fields: bool, projected_fields: bool) -> String {
    render_entry_markdown_with_truncation(e, hide_fields, projected_fields, None)
}

fn render_entry_markdown_with_truncation(
    e: &EntryProjection,
    hide_fields: bool,
    projected_fields: bool,
    truncation_notice: Option<String>,
) -> String {
    let index_tag = if e.from_index {
        " | Source: `index`"
    } else {
        ""
    };
    let mut lines = vec![
        format!("# {} (`{}`)", s_in(&e.title), s_in(&e.entry_ref)),
        String::new(),
        format!(
            "- KB: `{}` | Type: `{}` | Epistemic: `{}` | Path: `{}`{index_tag}",
            s_in(&e.kb),
            s_in(&e.entry_type),
            ep_badge(e.epistemic.state),
            s_in(&e.path)
        ),
        format!("- Hash: `{}`", s_in(&e.content_hash)),
    ];
    if !hide_fields && !e.fields.is_empty() {
        let domain_fields: Vec<String> = e
            .fields
            .iter()
            .filter(|(k, _)| projected_fields || !matches!(k.as_str(), "id" | "title" | "type"))
            .map(|(k, v)| format!("`{}={}`", s_in(k), s_in(&v.to_string())))
            .collect();
        if !domain_fields.is_empty() {
            lines.push(format!("- Fields: {}", domain_fields.join(", ")));
        }
    }
    if !e.omitted.is_empty() {
        let omitted_items: Vec<String> = e.omitted.iter().map(|s| s_in(s)).collect();
        lines.push(format!("- omitted: {}", omitted_items.join(", ")));
    }
    if let Some(mf) = e.meta_fields.as_ref().filter(|m| !m.is_empty()) {
        let pairs: Vec<String> = mf
            .iter()
            .map(|(k, v)| format!("`{}={}`", s_in(k), s_in(&v.to_string())))
            .collect();
        lines.push(format!("- Meta fields: {}", pairs.join(", ")));
    }
    for comp in &e.epistemic.compromised_premises {
        lines.push(format!(
            "- **Compromised premise** `{}:{}` (`{}`): {}",
            s_in(&comp.kb),
            s_in(&comp.id),
            ep_badge(comp.state),
            s_in(&comp.reason)
        ));
    }
    if !e.epistemic.contradicted_by.is_empty() {
        let contra: Vec<String> = e
            .epistemic
            .contradicted_by
            .iter()
            .map(|s| format!("`{}`", s_in(s)))
            .collect();
        lines.push(format!("- **Contradicted by:** {}", contra.join(", ")));
    }
    for warn in &e.warnings {
        lines.push(format!("- Warning: {}", s_in(warn)));
    }
    if let Some(outline) = &e.outline {
        render_entry_outline_markdown(&mut lines, outline);
    } else {
        lines.push(String::new());
        lines.push(s_ml(e.body.trim_end()));
        if e.body_truncated {
            lines.push(String::new());
            lines.push(truncation_notice.unwrap_or_else(|| {
                "_[body truncated — omit `--max-lines` for full body]_".to_owned()
            }));
        }
    }
    if !e.meta_tail.is_empty() || !e.meta_tail_omitted.is_empty() {
        render_meta_tail_markdown(&e.meta_tail, &e.meta_tail_omitted, &mut lines);
    }
    lines.join("\n")
}

fn render_meta_tail_markdown(
    meta_tail: &[MetaRecordWithStatus],
    omitted: &BTreeMap<String, usize>,
    lines: &mut Vec<String>,
) {
    lines.push(String::new());
    lines.push(format!("### Meta Tail ({})", meta_tail.len()));
    if !meta_tail.is_empty() {
        lines.push(String::new());
        lines.push("| Kind | Target | Author | Verdict | Status | Note |".to_owned());
        lines.push("| --- | --- | --- | --- | --- | --- |".to_owned());
        for item in meta_tail {
            let status_label = match &item.verification_status {
                Some(VerificationStatus::Fresh) => "FRESH".to_owned(),
                Some(VerificationStatus::Stale { .. }) => "STALE".to_owned(),
                Some(VerificationStatus::Superseded { superseded_by }) => {
                    format!("SUPERSEDED by {superseded_by}")
                }
                None => "-".to_owned(),
            };
            let verdict = item
                .record
                .verdict
                .as_deref()
                .filter(|v| !v.is_empty())
                .unwrap_or("-");
            lines.push(format!(
                "| `{}` | `{}` | {} | {} | {} | {} |",
                item.record.kind.as_str(),
                esc_cell(&item.record.target),
                esc_cell(&item.record.author),
                esc_cell(verdict),
                esc_cell(&status_label),
                esc_cell(&item.record.note)
            ));
        }
    }
    if !omitted.is_empty() {
        let summary: Vec<String> = omitted
            .iter()
            .map(|(k, v)| format!("`{}`={v}", s_in(k)))
            .collect();
        lines.push(String::new());
        lines.push(format!("- Omitted older: {}", summary.join(", ")));
    }
}

fn render_left_out_markdown(left_out: &[LeftOutItem], lines: &mut Vec<String>) {
    if left_out.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push(format!("## Left Out ({})", left_out.len()));
    lines.push(String::new());
    lines.push("| Section | ID | Reason |".to_owned());
    lines.push("| --- | --- | --- |".to_owned());
    for item in left_out.iter().take(MAX_LEFT_OUT_MARKDOWN_ITEMS) {
        lines.push(format!(
            "| {} | `{}` | {} |",
            esc_cell(&item.section),
            esc_cell(&item.id),
            esc_cell(&item.reason)
        ));
    }
    if left_out.len() > MAX_LEFT_OUT_MARKDOWN_ITEMS {
        let more = left_out.len() - MAX_LEFT_OUT_MARKDOWN_ITEMS;
        lines.push(String::new());
        lines.push(format!("_... (+{more} more)_"));
    }
}

fn render_orient_markdown(o: &OrientOutcome) -> String {
    if o.cold_copy {
        if let Some(focal) = &o.focal_entry {
            let mut out = crate::render::orient::format_cold_copy_prose_sanitized(focal);
            if focal.body_truncated {
                let notice = match crate::render::orient::extract_truncated_budget_words(o, focal) {
                    Some(words) => format!(
                        "\n\n_[body truncated at {words} words — increase `--budget` for full body]_"
                    ),
                    None => "\n\n_[body truncated — increase `--budget` for full body]_".to_owned(),
                };
                out.push_str(&notice);
            }
            return out;
        }
        return String::new();
    }
    let mut lines = vec![format!("# Library: `{}`", s_in(&o.library))];
    if o.from_index {
        lines.push("- Source: `index`".to_owned());
    }
    if !o.unreadable_kbs.is_empty() {
        let names: Vec<String> = o
            .unreadable_kbs
            .iter()
            .map(|u| format!("`{}`", s_in(&u.kb)))
            .collect();
        lines.push(format!("- Unreadable KBs: {}", names.join(", ")));
    }
    if let Some(prof) = &o.profile {
        lines.push(format!("- Profile: `{}`", s_in(prof)));
    }
    if let Some(lease) = &o.lease {
        lines.push(format!("- {}", format_lease_bullet(lease)));
    }
    append_warning_bullets(&mut lines, &o.warnings);
    if !o.epistemic_counts.is_empty() {
        let ep: Vec<String> = o
            .epistemic_counts
            .iter()
            .map(|(k, v)| format!("`{}`={v}", s_in(k)))
            .collect();
        lines.push(format!("- Epistemic counts: {}", ep.join(", ")));
    }
    if !o.kbs.is_empty() {
        lines.push(String::new());
        lines.push("| KB | Entries | Types |".to_owned());
        lines.push("| --- | ---: | --- |".to_owned());
        for kb in &o.kbs {
            let tnames: Vec<&str> = kb.types.keys().map(String::as_str).collect();
            lines.push(format!(
                "| `{}` | {} | {} |",
                esc_cell(&kb.kb),
                kb.total_entries,
                esc_cell(&tnames.join(", "))
            ));
        }
    }
    if let Some(focal) = &o.focal_entry {
        let notice =
            focal.body_truncated.then(
                || match crate::render::orient::extract_truncated_budget_words(o, focal) {
                    Some(words) => format!(
                        "_[body truncated at {words} words — increase `--budget` for full body]_"
                    ),
                    None => "_[body truncated — increase `--budget` for full body]_".to_owned(),
                },
            );
        lines.push(String::new());
        lines.push(render_entry_markdown_with_truncation(
            focal, false, false, notice,
        ));
    }
    for (sec_name, hits) in &o.sections {
        lines.push(String::new());
        lines.push(format!("## {} ({})", s_in(sec_name), hits.len()));
        lines.push(String::new());
        lines.push("| Ref | Type | Epistemic | Title |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for h in hits {
            lines.push(format!(
                "| `{}` | {} | {} | {} |",
                esc_cell(&h.entry_ref),
                esc_cell(&h.entry_type),
                ep_badge(h.epistemic_state),
                esc_cell(&h.title)
            ));
        }
    }
    render_left_out_markdown(&o.left_out, &mut lines);
    lines.join("\n")
}

pub(crate) fn esc_cell(raw: &str) -> String {
    let norm = raw
        .replace("\r\n", "\n")
        .replace('|', "\\|")
        .replace('\n', " ");
    s_in(&norm)
}

fn ep_badge(state: EpistemicState) -> &'static str {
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
