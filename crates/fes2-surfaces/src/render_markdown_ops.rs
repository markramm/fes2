//! Markdown renderers for operational, graph, schema, lint, and queue outcomes.

use crate::render::RenderView;
use crate::render_markdown::esc_cell;
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{
    LintOutcome, LintSeverity, MigrateOutcome, NeighborsOutcome, Outcome, QueryOutcome,
    SchemaOutcome, SyncOutcome,
};

pub(crate) fn render_migrate_markdown(m: &MigrateOutcome) -> String {
    let mut out = format!(
        "## Migrate `{}`\n\n- Output: `{}`\n- Scanned: {}\n- Migrated: {}\n- Meta records: {}",
        s_in(&m.source),
        s_in(m.output_dir.as_deref().unwrap_or("(in-place)")),
        m.files_scanned,
        m.entries_migrated,
        m.meta_records_written
    );
    if m.qualify_cross_kb_links || m.links_qualified > 0 {
        out.push_str(&format!(
            "\n- Links qualified: {} | Ambiguous skipped: {} | Missing skipped: {}",
            m.links_qualified, m.links_ambiguous_skipped, m.links_missing_skipped
        ));
    }
    if !m.moved_fields.is_empty() {
        let pairs: Vec<String> = m
            .moved_fields
            .iter()
            .map(|(k, v)| format!("`{}`={v}", s_in(k)))
            .collect();
        out.push_str(&format!("\n- Moved fields: {}", pairs.join(", ")));
    }
    for (kb, fields) in &m.per_kb_moved_fields {
        let pairs: Vec<String> = fields
            .iter()
            .map(|(k, v)| format!("`{}`={v}", s_in(k)))
            .collect();
        out.push_str(&format!("\n- Moved (`{}`): {}", s_in(kb), pairs.join(", ")));
    }
    if !m.rare_fields.is_empty() {
        let items: Vec<String> = m
            .rare_fields
            .iter()
            .map(|r| {
                format!(
                    "`{}:{}.{}` ({})",
                    s_in(&r.kb),
                    s_in(&r.entry_type),
                    s_in(&r.field),
                    r.count
                )
            })
            .collect();
        out.push_str(&format!("\n- Rare fields (<3): {}", items.join(", ")));
    }
    out
}

pub(crate) fn render_sync_markdown(s: &SyncOutcome) -> String {
    let synced: Vec<String> = s.kbs_synced.iter().map(|k| s_in(k)).collect();
    let mut out = if s.entries_embedded > 0
        || s.chunks_embedded > 0
        || s.chunks_skipped > 0
        || s.chunks_pruned > 0
    {
        format!(
            "- Synced `{}` ([{}]): indexed={}, removed={}, embedded={} entries ({} chunks, skipped={}, pruned={})",
            s_in(&s.library),
            synced.join(", "),
            s.files_indexed,
            s.files_removed,
            s.entries_embedded,
            s.chunks_embedded,
            s.chunks_skipped,
            s.chunks_pruned
        )
    } else {
        format!(
            "- Synced `{}` ([{}]): indexed={}, removed={}",
            s_in(&s.library),
            synced.join(", "),
            s.files_indexed,
            s.files_removed
        )
    };
    for warn in &s.warnings {
        out.push_str(&format!("\n- Warning: `{}`", s_in(warn)));
    }
    out
}

pub(crate) fn render_tags_markdown(q: &QueryOutcome) -> String {
    let searched: Vec<String> = q.searched.iter().map(|k| s_in(k)).collect();
    let mut lines = vec![
        format!("## Tags (`{}`)", s_in(&q.library)),
        String::new(),
        format!("- Entries: {} | Searched: {}", q.total, searched.join(", ")),
        String::new(),
    ];
    let buckets: Vec<_> = q
        .facets
        .get("tags")
        .into_iter()
        .flatten()
        .filter(|b| b.value != "(unset)")
        .collect();
    if buckets.is_empty() {
        lines.push("_No tags found._".to_owned());
    } else {
        lines.push("| Tag | Count |".to_owned());
        lines.push("| --- | ---: |".to_owned());
        for b in buckets {
            lines.push(format!("| {} | {} |", esc_cell(&b.value), b.count));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_neighbors_markdown(n: &NeighborsOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Neighbors: `{}:{}` ({} edges)",
            s_in(&n.kb),
            s_in(&n.id),
            n.edges.len()
        ),
        String::new(),
    ];
    if n.edges.is_empty() {
        lines.push("_No edges found._".to_owned());
    } else {
        lines.push("| Direction | Relation | Target | Epistemic | Hop |".to_owned());
        lines.push("| --- | --- | --- | --- | ---: |".to_owned());
        for e in &n.edges {
            let ep = crate::render::format_neighbor_status(e);
            let target = format!("{}:{}", e.kb, e.id);
            lines.push(format!(
                "| {} | `{}` | `{}` | {} | {} |",
                esc_cell(&e.direction.to_string()),
                esc_cell(&e.relation),
                esc_cell(&target),
                esc_cell(&ep),
                e.hop
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_lint_markdown(l: &LintOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Lint Report (`{}`): checked={}, errors={}, warnings={}",
            s_in(&l.library),
            l.checked_entries,
            l.error_count,
            l.warning_count
        ),
        String::new(),
    ];
    if (l.summary || l.broken_links.total > 0 || l.truncated) && !l.per_kb.is_empty() {
        lines.push("| KB | Checked | Errors | Warnings | Broken Links | Missing | Unqualified Cross-KB | Ambiguous Cross-KB |".to_owned());
        lines.push("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |".to_owned());
        for (kb_name, kb_sum) in &l.per_kb {
            lines.push(format!(
                "| `{}` | {} | {} | {} | {} | {} | {} | {} |",
                esc_cell(kb_name),
                kb_sum.checked_entries,
                kb_sum.error_count,
                kb_sum.warning_count,
                kb_sum.broken_links.total,
                kb_sum.broken_links.missing,
                kb_sum.broken_links.unqualified_cross_kb,
                kb_sum.broken_links.ambiguous_cross_kb
            ));
        }
        lines.push(String::new());
    }
    if l.summary {
        return lines.join("\n");
    }
    if l.findings.is_empty() {
        lines.push("_No lint findings._".to_owned());
    } else {
        lines.push("| Severity | Entry | Path | Rule | Classification | Message |".to_owned());
        lines.push("| --- | --- | --- | --- | --- | --- |".to_owned());
        for f in &l.findings {
            let sev = match f.severity {
                LintSeverity::Error => "ERROR",
                LintSeverity::Warning => "WARN",
            };
            let cls = f.classification.map_or("-", |c| c.as_str());
            lines.push(format!(
                "| {sev} | `{}` | `{}` | `{}` | `{cls}` | {} |",
                esc_cell(f.id.as_deref().unwrap_or("-")),
                esc_cell(&f.path),
                esc_cell(&f.rule),
                esc_cell(&f.message)
            ));
        }
    }
    lines.join("\n")
}

pub(crate) fn render_schema_markdown(s: &SchemaOutcome) -> String {
    let mut lines = vec![format!("# Schema (`{}`)", s_in(&s.library))];
    for kb in &s.kbs {
        lines.push(String::new());
        lines.push(format!("## KB `{}`", s_in(&kb.kb)));
        lines.push(String::new());
        lines.push("| Type | States | Fields |".to_owned());
        lines.push("| --- | --- | --- |".to_owned());
        for (tname, tsum) in &kb.types {
            let fields: Vec<String> = tsum.fields.keys().cloned().collect();
            let states = if tsum.states.is_empty() {
                "-".to_owned()
            } else {
                tsum.states.join(", ")
            };
            lines.push(format!(
                "| `{}` | {} | {} |",
                esc_cell(tname),
                esc_cell(&states),
                esc_cell(&fields.join(", "))
            ));
        }
        crate::render_schema_protocols::append_claimable_schema_markdown(&mut lines, kb);
    }
    lines.join("\n")
}

pub(crate) fn render_queue_markdown(outcome: &Outcome, view: RenderView) -> String {
    match outcome {
        Outcome::QueueBoard(b) => {
            let mut lines = vec![
                format!("## Queue Board (`{}`)", s_in(&b.library)),
                String::new(),
            ];
            if b.summary {
                lines.push("| Lane | Count |".to_owned());
                lines.push("| --- | ---: |".to_owned());
                for (lane, items) in b.ordered_lanes() {
                    let total = b.lane_totals.get(lane).copied().unwrap_or(items.len());
                    lines.push(format!("| {} | {} |", esc_cell(lane), total));
                }
                return lines.join("\n");
            }
            lines.push("| Lane | Ref | Priority | Status | Title |".to_owned());
            lines.push("| --- | --- | --- | --- | --- |".to_owned());
            for (lane, items) in b.ordered_lanes() {
                for item in items {
                    let status = if item.parked || item.parked_awaiting.is_some() {
                        format!("{} [parked]", item.disk_status)
                    } else {
                        item.disk_status.clone()
                    };
                    lines.push(format!(
                        "| {} | `{}` | {} | {} | {} |",
                        esc_cell(lane),
                        esc_cell(&item.entry_ref),
                        esc_cell(item.priority.as_deref().unwrap_or("-")),
                        esc_cell(&status),
                        esc_cell(&item.title)
                    ));
                }
            }
            lines.join("\n")
        }
        Outcome::QueueReady(r) => {
            let mut lines = vec![
                format!(
                    "## Ready Queue (`{}`, total={})",
                    s_in(&r.library),
                    r.total_ready
                ),
                String::new(),
                "| Ref | Priority | Status | Title |".to_owned(),
                "| --- | --- | --- | --- |".to_owned(),
            ];
            for item in &r.items {
                lines.push(format!(
                    "| `{}` | {} | {} | {} |",
                    esc_cell(&item.entry_ref),
                    esc_cell(item.priority.as_deref().unwrap_or("-")),
                    esc_cell(&item.disk_status),
                    esc_cell(&item.title)
                ));
            }
            lines.join("\n")
        }
        other @ (Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Query(_)
        | Outcome::Entry(_)
        | Outcome::Entries(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::Meta(_)
        | Outcome::MetaStaleDiff(_)
        | Outcome::MetaInline(_)
        | Outcome::Neighbors(_)
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueCheckReady(_)
        | Outcome::QueueReviewQueue(_)
        | Outcome::QueueOldest(_)
        | Outcome::QueueRetestDue(_)
        | Outcome::QueueAsks(_)
        | Outcome::QueuePullNext(_)
        | Outcome::QueueReview(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::ArtifactAttach(_)
        | Outcome::ArtifactVerify(_)
        | Outcome::ArtifactSlice(_)
        | Outcome::Migrate(_)
        | Outcome::CacheGc(_)
        | Outcome::Sync(_)
        | Outcome::Health(_)) => crate::render::render_outcome_with_view(
            other,
            crate::cli_args::OutputFormat::Text,
            view,
        ),
    }
}
