use crate::render::RenderView;
use crate::render_artifact::{
    render_artifact_attach_markdown, render_artifact_slice_markdown,
    render_artifact_verify_markdown,
};
use crate::render_meta::{
    render_meta_inline_markdown, render_meta_markdown, render_meta_stale_diff_markdown,
};
use crate::render_sanitize::sanitize_terminal_inline as s_in;
use fes2_model::{
    EntryProjection, EpistemicState, LintOutcome, LintSeverity, NeighborsOutcome, OrientOutcome,
    Outcome, QueryOutcome, SchemaOutcome,
};

pub(crate) fn render_markdown_outcome(outcome: &Outcome, view: RenderView) -> String {
    let hide_entry_fields = view.hide_entry_fields;
    match outcome {
        Outcome::Query(q) if view.tags_only => render_tags_markdown(q),
        Outcome::Query(q) => render_query_markdown(q),
        Outcome::Entry(e) => render_entry_markdown(e, hide_entry_fields),
        Outcome::Entries(list) => list
            .iter()
            .map(|e| render_entry_markdown(e, hide_entry_fields))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n"),
        Outcome::Orient(o) => render_orient_markdown(o),
        Outcome::Neighbors(n) => render_neighbors_markdown(n),
        Outcome::Meta(m) => render_meta_markdown(m, view),
        Outcome::MetaStaleDiff(m) => render_meta_stale_diff_markdown(m),
        Outcome::MetaInline(m) => render_meta_inline_markdown(m),
        Outcome::Lint(l) => render_lint_markdown(l),
        Outcome::Schema(s) => render_schema_markdown(s),
        Outcome::Init(i) => format!(
            "## Initialized `{}`\n\n- Path: `{}`\n- Template: `{:?}`\n- Types: `{}`",
            i.kb,
            i.path,
            i.template,
            i.types.join("`, `")
        ),
        Outcome::Section(s) => format!(
            "## {} (`{}`)\n\n- Lines: {}..{}\n- `value_hash`: `{}`\n\n{}",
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
                "- **{}** (`{}`) [{}]{dry_tag} changed=`{}` hash=`{}`",
                s_in(&w.entry_ref),
                s_in(&w.path),
                ep_badge(w.epistemic_state),
                w.changed,
                s_in(&w.content_hash)
            );
            if let Some(diff) = &w.diff {
                out.push_str("\n\n```diff\n");
                out.push_str(diff.trim_end());
                out.push_str("\n```");
            }
            for warn in &w.warnings {
                out.push_str(&format!("\n- Warning: {}", s_in(warn)));
            }
            out
        }
        Outcome::Feedback(f) => format!("- Feedback recorded: `{}` (`{}`)", f.path, f.slug),
        Outcome::Sync(s) => render_sync_markdown(s),
        Outcome::Health(h) => format!(
            "## Library Health: `{}`\n\n- KBs: `{}`\n- Entries: {}\n- Cache: `{}`",
            h.library,
            h.kbs.join("`, `"),
            h.total_entries,
            h.cache_db_path
        ),
        Outcome::Commit(c) => format!(
            "- Commit `{}` ({} paths): {}",
            c.commit_sha
                .as_deref()
                .unwrap_or(if c.dry_run { "dry-run" } else { "noop" }),
            c.committed_paths.len(),
            c.committed_paths.join(", ")
        ),
        Outcome::ArtifactAttach(a) => render_artifact_attach_markdown(a),
        Outcome::ArtifactVerify(v) => render_artifact_verify_markdown(v),
        Outcome::ArtifactSlice(s) => render_artifact_slice_markdown(s),
        Outcome::Migrate(m) => render_migrate_markdown(m),
        Outcome::CacheGc(c) => format!(
            "## Cache GC (`{}`)\n\n- Dry run: `{}`\n- Scanned DBs: {}\n- Kept DBs: {}\n- Removed DBs: {} ({} files)\n- Reclaimed bytes: {}",
            c.cache_dir, c.dry_run, c.scanned_dbs, c.kept_dbs, c.removed_dbs, c.removed_files, c.reclaimed_bytes
        ),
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
        | Outcome::QueuePulse(_) => render_queue_markdown(outcome, view),
    }
}

fn render_migrate_markdown(m: &fes2_model::MigrateOutcome) -> String {
    let mut out = format!(
        "## Migrate `{}`\n\n- Output: `{}`\n- Scanned: {}\n- Migrated: {}\n- Meta records: {}",
        m.source,
        m.output_dir.as_deref().unwrap_or("(in-place)"),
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
            .map(|(k, v)| format!("`{k}`={v}"))
            .collect();
        out.push_str(&format!("\n- Moved fields: {}", pairs.join(", ")));
    }
    for (kb, fields) in &m.per_kb_moved_fields {
        let pairs: Vec<String> = fields.iter().map(|(k, v)| format!("`{k}`={v}")).collect();
        out.push_str(&format!("\n- Moved (`{kb}`): {}", pairs.join(", ")));
    }
    if !m.rare_fields.is_empty() {
        let items: Vec<String> = m
            .rare_fields
            .iter()
            .map(|r| format!("`{}:{}.{}` ({})", r.kb, r.entry_type, r.field, r.count))
            .collect();
        out.push_str(&format!("\n- Rare fields (<3): {}", items.join(", ")));
    }
    out
}

fn render_sync_markdown(s: &fes2_model::SyncOutcome) -> String {
    let mut out = if s.entries_embedded > 0
        || s.chunks_embedded > 0
        || s.chunks_skipped > 0
        || s.chunks_pruned > 0
    {
        format!(
            "- Synced `{}` ([{}]): indexed={}, removed={}, embedded={} entries ({} chunks, skipped={}, pruned={})",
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
            "- Synced `{}` ([{}]): indexed={}, removed={}",
            s.library,
            s.kbs_synced.join(", "),
            s.files_indexed,
            s.files_removed
        )
    };
    for warn in &s.warnings {
        out.push_str(&format!("\n- Warning: `{warn}`"));
    }
    out
}

pub(crate) fn render_tags_markdown(q: &QueryOutcome) -> String {
    let mut lines = vec![
        format!("## Tags (`{}`)", q.library),
        String::new(),
        format!(
            "- Entries: {} | Searched: {}",
            q.total,
            q.searched.join(", ")
        ),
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

fn render_query_markdown(q: &QueryOutcome) -> String {
    let not_searched_tag = if q.not_searched.is_empty() {
        String::new()
    } else {
        format!(" | Not searched: {}", q.not_searched.join(", "))
    };
    let mut lines = vec![
        format!("## Query Results (`{}`)", q.library),
        String::new(),
        format!(
            "- Match: `{:?}` | Total: {} | Searched: {}{not_searched_tag}",
            q.match_verdict,
            q.total,
            q.searched.join(", ")
        ),
    ];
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
            if has_date {
                let date_str = h
                    .fields
                    .get("date")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("-");
                lines.push(format!(
                    "| `{}` | {} | {} | {} | {} | `{}` |",
                    h.entry_ref,
                    esc_cell(&h.entry_type),
                    esc_cell(date_str),
                    ep_badge(h.epistemic_state),
                    esc_cell(&h.title),
                    esc_cell(&h.path)
                ));
            } else {
                lines.push(format!(
                    "| `{}` | {} | {} | {} | `{}` |",
                    h.entry_ref,
                    esc_cell(&h.entry_type),
                    ep_badge(h.epistemic_state),
                    esc_cell(&h.title),
                    esc_cell(&h.path)
                ));
            }
        }
    }
    for (field, buckets) in &q.facets {
        lines.push(String::new());
        lines.push(format!("### Facet: `{field}`"));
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
            "- Aggregation `{key}`: sum={:.2}, avg={:.2}, min={:.2}, max={:.2} (n={}, entries={})",
            agg.sum, agg.avg, agg.min, agg.max, agg.count, agg.entry_count
        ));
    }
    lines.join("\n")
}

fn render_entry_markdown(e: &EntryProjection, hide_fields: bool) -> String {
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
            .filter(|(k, _)| !matches!(k.as_str(), "id" | "title" | "type"))
            .map(|(k, v)| format!("`{}={}`", s_in(k), s_in(&v.to_string())))
            .collect();
        if !domain_fields.is_empty() {
            lines.push(format!("- Fields: {}", domain_fields.join(", ")));
        }
    }
    if let Some(mf) = e.meta_fields.as_ref().filter(|m| !m.is_empty()) {
        let pairs: Vec<String> = mf
            .iter()
            .map(|(k, v)| format!("`{}={}`", s_in(k), s_in(&v.to_string())))
            .collect();
        lines.push(format!("- Meta fields: {}", pairs.join(", ")));
    }
    for warn in &e.warnings {
        lines.push(format!("- Warning: {}", s_in(warn)));
    }
    lines.push(String::new());
    lines.push(e.body.trim_end().to_owned());
    lines.join("\n")
}

fn render_orient_markdown(o: &OrientOutcome) -> String {
    if o.cold_copy {
        if let Some(focal) = &o.focal_entry {
            let mut out = crate::render_orient::format_cold_copy_prose(focal);
            if focal.body_truncated {
                let notice = match crate::render_orient::extract_truncated_budget_words(o, focal) {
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
    let mut lines = vec![format!("# Library: `{}`", o.library)];
    if o.from_index {
        lines.push("- Source: `index`".to_owned());
    }
    if let Some(prof) = &o.profile {
        lines.push(format!("- Profile: `{prof}`"));
    }
    if !o.kbs.is_empty() {
        lines.push(String::new());
        lines.push("| KB | Entries | Types |".to_owned());
        lines.push("| --- | ---: | --- |".to_owned());
        for kb in &o.kbs {
            let tnames: Vec<&str> = kb.types.keys().map(String::as_str).collect();
            lines.push(format!(
                "| `{}` | {} | {} |",
                kb.kb,
                kb.total_entries,
                tnames.join(", ")
            ));
        }
    }
    if let Some(focal) = &o.focal_entry {
        lines.push(String::new());
        lines.push(render_entry_markdown(focal, false));
    }
    for (sec_name, hits) in &o.sections {
        lines.push(String::new());
        lines.push(format!("## {sec_name} ({})", hits.len()));
        lines.push(String::new());
        lines.push("| Ref | Type | Epistemic | Title |".to_owned());
        lines.push("| --- | --- | --- | --- |".to_owned());
        for h in hits {
            lines.push(format!(
                "| `{}` | {} | {} | {} |",
                h.entry_ref,
                esc_cell(&h.entry_type),
                ep_badge(h.epistemic_state),
                esc_cell(&h.title)
            ));
        }
    }
    lines.join("\n")
}

fn render_neighbors_markdown(n: &NeighborsOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Neighbors: `{}:{}` ({} edges)",
            n.kb,
            n.id,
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
            lines.push(format!(
                "| {} | `{}` | `{}:{}` | {} | {} |",
                e.direction, e.relation, e.kb, e.id, ep, e.hop
            ));
        }
    }
    lines.join("\n")
}

fn render_lint_markdown(l: &LintOutcome) -> String {
    let mut lines = vec![
        format!(
            "## Lint Report (`{}`): checked={}, errors={}, warnings={}",
            l.library, l.checked_entries, l.error_count, l.warning_count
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

fn render_schema_markdown(s: &SchemaOutcome) -> String {
    let mut lines = vec![format!("# Schema (`{}`)", s.library)];
    for kb in &s.kbs {
        lines.push(String::new());
        lines.push(format!("## KB `{}`", kb.kb));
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
                "| `{tname}` | {} | {} |",
                esc_cell(&states),
                esc_cell(&fields.join(", "))
            ));
        }
    }
    lines.join("\n")
}

fn render_queue_markdown(outcome: &Outcome, view: RenderView) -> String {
    match outcome {
        Outcome::QueueBoard(b) => {
            let mut lines = vec![format!("## Queue Board (`{}`)", b.library), String::new()];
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
                    lines.push(format!(
                        "| {} | `{}` | {} | {} | {} |",
                        esc_cell(lane),
                        item.entry_ref,
                        item.priority.as_deref().unwrap_or("-"),
                        esc_cell(&item.disk_status),
                        esc_cell(&item.title)
                    ));
                }
            }
            lines.join("\n")
        }
        Outcome::QueueReady(r) => {
            let mut lines = vec![
                format!("## Ready Queue (`{}`, total={})", r.library, r.total_ready),
                String::new(),
                "| Ref | Priority | Status | Title |".to_owned(),
                "| --- | --- | --- | --- |".to_owned(),
            ];
            for item in &r.items {
                lines.push(format!(
                    "| `{}` | {} | {} | {} |",
                    item.entry_ref,
                    item.priority.as_deref().unwrap_or("-"),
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

pub(crate) fn esc_cell(raw: &str) -> String {
    s_in(&raw.replace('|', "\\|").replace('\n', " "))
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
