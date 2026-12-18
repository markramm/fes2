use crate::render_artifact::{
    summarize_artifact_attach_mcp, summarize_artifact_slice_mcp, summarize_artifact_verify_mcp,
};
use fes2_model::{
    EntryProjection, EpistemicState, LintOutcome, LintSeverity, MetaOutcome, MigrateOutcome,
    NeighborsOutcome, OrientOutcome, Outcome, QueryOutcome, SchemaOutcome, SyncOutcome,
};

pub(crate) fn summarize_outcome_for_mcp(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Init(i) => format!(
            "[{}] initialized KB '{}' at {} (template={:?}, types=[{}])",
            i.library,
            i.kb,
            i.path,
            i.template,
            i.types.join(", ")
        ),
        Outcome::Orient(o) => summarize_orient(o),
        Outcome::Query(q) => summarize_query(q),
        Outcome::Entry(e) => summarize_entry(e),
        Outcome::Entries(list) => summarize_entries(list),
        Outcome::Section(s) => {
            let preview = first_line_preview(&s.content, 100);
            format!(
                "[{}] {} {} (L{}..L{}, value_hash={})\n{}",
                s.library, s.entry_ref, s.selector, s.start_line, s.end_line, s.value_hash, preview
            )
        }
        Outcome::Write(w) => format!(
            "[{}] {} -> {} [{}] changed={} dry_run={} hash={}",
            w.library,
            w.entry_ref,
            w.path,
            ep_label(w.epistemic_state),
            w.changed,
            w.dry_run,
            w.content_hash
        ),
        Outcome::Meta(m) => summarize_meta(m),
        Outcome::MetaStaleDiff(m) => format!(
            "[{}] {}:{} [{}] stale_diffs={}",
            m.library,
            m.kb,
            m.id,
            ep_label(m.epistemic.state),
            m.stale_count
        ),
        Outcome::MetaInline(m) => format!(
            "[{}] meta inline (dry_run={}): scanned={}, updated={}",
            m.library, m.dry_run, m.entries_scanned, m.entries_updated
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
        Outcome::Commit(c) => format!(
            "[{}] commit {} ({} paths)",
            c.library,
            c.commit_sha
                .as_deref()
                .unwrap_or(if c.dry_run { "dry-run" } else { "noop" }),
            c.committed_paths.len()
        ),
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
    if !s.warnings.is_empty() {
        out.push_str(&format!(" ({} warning(s))", s.warnings.len()));
    }
    out
}

fn summarize_queue_outcome(outcome: &Outcome) -> String {
    match outcome {
        Outcome::QueueBoard(b) => format!(
            "[{}] queue board: ready={} proposed={} active_leases={} lanes={}",
            b.library,
            b.ready_count,
            b.proposed_count,
            b.active_leases.len(),
            b.lanes.len()
        ),
        Outcome::QueueReady(r) => summarize_queue_ready(r),
        Outcome::QueueCheckReady(c) => format!(
            "[{}] {} ready={} (status={}, reasons={})",
            c.library,
            c.entry_ref,
            c.ready,
            c.status,
            c.reasons.len()
        ),
        Outcome::QueueReviewQueue(r) => format!(
            "[{}] review_queue={} showing={}",
            r.library,
            r.total,
            r.items.len()
        ),
        Outcome::QueueOldest(o) => format!(
            "[{}] oldest_ready={} showing={}",
            o.library,
            o.total_ready,
            o.items.len()
        ),
        Outcome::QueueRetestDue(r) => format!(
            "[{}] retest_due={} showing={}",
            r.library,
            r.total,
            r.items.len()
        ),
        Outcome::QueueAsks(a) => {
            format!("[{}] asks={} showing={}", a.library, a.total, a.items.len())
        }
        Outcome::QueuePullNext(p) => match (&p.item, &p.lease) {
            (Some(item), Some(lease)) => format!(
                "[{}] pulled {} worker={} expires={}",
                p.library, item.entry_ref, lease.worker_id, lease.expires_at
            ),
            _ => format!("[{}] pull_next: queue empty (0 ready items)", p.library),
        },
        Outcome::QueueReview(r) => format!(
            "[{}] {}:{} reviewed verdict={} ({} -> {}, meta={})",
            r.library,
            r.kb,
            r.id,
            r.verdict.as_str(),
            r.from_status,
            r.to_status,
            r.review_id
        ),
        Outcome::Lease(l) => match &l.lease {
            Some(rec) => format!(
                "[{}] {}:{} {} worker={} expires={}",
                l.library, l.kb, l.id, l.action, rec.worker_id, rec.expires_at
            ),
            None => format!("[{}] {}:{} {}", l.library, l.kb, l.id, l.action),
        },
        Outcome::QueuePulse(p) => format!(
            "[{}] pulse: active_leases={} proposed={} recent_meta={}",
            p.library,
            p.active_leases.len(),
            p.proposed.len(),
            p.recent_meta.len()
        ),
        Outcome::Init(_)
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

fn summarize_queue_ready(r: &fes2_model::QueueReadyOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] ready={} showing={}",
        r.library,
        r.total_ready,
        r.items.len()
    )];
    for item in r.items.iter().take(4) {
        let prio = item.priority.as_deref().unwrap_or("-");
        lines.push(format!(
            "  {} (prio={prio}, status={}) — {}",
            item.entry_ref, item.disk_status, item.title
        ));
    }
    if r.items.len() > 4 {
        lines.push(format!(
            "  ... ({} more in structuredContent)",
            r.items.len() - 4
        ));
    }
    lines.join("\n")
}

fn summarize_orient(o: &OrientOutcome) -> String {
    if o.cold_copy {
        if let Some(focal) = &o.focal_entry {
            let mut out = crate::render_orient::format_cold_copy_prose(focal);
            if focal.body_truncated {
                let notice = match crate::render_orient::extract_truncated_budget_words(o, focal) {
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
    if let Some(focal) = &o.focal_entry {
        lines.push(format!(
            "  focal: {} [{}] ({}) — {}",
            focal.entry_ref,
            ep_label(focal.epistemic.state),
            focal.entry_type,
            focal.title
        ));
    }
    if let Some(lease) = &o.lease {
        lines.push(format!(
            "  lease: worker={} expires={}",
            lease.worker_id, lease.expires_at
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
    for kb in o.kbs.iter().take(6usize.saturating_sub(lines.len())) {
        lines.push(format!("  kb {}: {} entries", kb.kb, kb.total_entries));
    }
    lines.truncate(6);
    lines.join("\n")
}

fn summarize_query(q: &QueryOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] match={:?} total={} showing={} searched=[{}]",
        q.library,
        q.match_verdict,
        q.total,
        q.hits.len(),
        q.searched.join(", ")
    )];
    let max_hits = if q.hits.len() > 4 || q.total > q.hits.len() {
        4
    } else {
        5
    };
    for h in q.hits.iter().take(max_hits) {
        lines.push(format!(
            "  {} [{}] ({}) — {}",
            h.entry_ref,
            ep_label(h.epistemic_state),
            h.entry_type,
            h.title
        ));
    }
    if q.total > max_hits && q.hits.len() >= max_hits {
        lines.push(format!(
            "  ... ({} total; full hits in structuredContent)",
            q.total
        ));
    }
    for (field, buckets) in &q.facets {
        let parts: Vec<String> = buckets
            .iter()
            .take(4)
            .map(|b| format!("{}={}", b.value, b.count))
            .collect();
        let extra = if buckets.len() > 4 { ", ..." } else { "" };
        lines.push(format!("facets[{field}]: {}{extra}", parts.join(", ")));
    }
    for (key, agg) in q.aggregations.iter().take(5) {
        lines.push(format!(
            "agg[{key}]: sum={:.2} avg={:.2} min={:.2} max={:.2} (n={}, entries={})",
            agg.sum, agg.avg, agg.min, agg.max, agg.count, agg.entry_count
        ));
    }
    if q.aggregations.len() > 5 {
        lines.push(format!(
            "  ... (+{} more aggregations in structuredContent)",
            q.aggregations.len() - 5
        ));
    }
    lines.join("\n")
}

fn summarize_entry(e: &EntryProjection) -> String {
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
    if let Some(mf) = &e.meta_fields {
        let keys: Vec<&str> = mf.keys().map(String::as_str).collect();
        out.push_str(&format!("\nmeta_fields: [{}]", keys.join(", ")));
    }
    for warn in &e.warnings {
        out.push_str(&format!("\nwarning: {warn}"));
    }
    out
}

fn summarize_entries(list: &[EntryProjection]) -> String {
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

fn summarize_meta(m: &MetaOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} [{}] records={}",
        m.library,
        m.kb,
        m.id,
        ep_label(m.epistemic.state),
        m.records.len()
    )];
    let max_rows = if m.records.len() > 5 { 4 } else { 5 };
    for r in m.records.iter().rev().take(max_rows) {
        lines.push(format!(
            "  {} {} ({}): {}",
            r.record.kind.as_str(),
            r.record.target,
            r.record.author,
            first_line_preview(&r.record.note, 80)
        ));
    }
    if m.records.len() > 5 {
        lines.push(format!(
            "  ... ({} older records in structuredContent)",
            m.records.len() - max_rows
        ));
    }
    lines.join("\n")
}

fn summarize_neighbors(n: &NeighborsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} edges={}",
        n.library,
        n.kb,
        n.id,
        n.edges.len()
    )];
    let max_rows = if n.edges.len() > 5 { 4 } else { 5 };
    for e in n.edges.iter().take(max_rows) {
        let status = match e.epistemic_state {
            Some(state) => ep_label(state).to_owned(),
            None if !e.resolved && !e.candidate_kbs.is_empty() => format!(
                "missing in {}; exists in {}",
                e.kb,
                e.candidate_kbs.join(", ")
            ),
            None => "missing".to_owned(),
        };
        lines.push(format!(
            "  {} --{}--> {}:{} [{status}]",
            e.direction, e.relation, e.kb, e.id
        ));
    }
    if n.edges.len() > 5 {
        lines.push(format!(
            "  ... ({} more edges in structuredContent)",
            n.edges.len() - max_rows
        ));
    }
    lines.join("\n")
}

fn summarize_schema(s: &SchemaOutcome) -> String {
    let mut lines = vec![format!("[{}] schema kbs={}", s.library, s.kbs.len())];
    let max_rows = if s.kbs.len() > 5 { 4 } else { 5 };
    for kb in s.kbs.iter().take(max_rows) {
        let tnames: Vec<&str> = kb.types.keys().map(String::as_str).collect();
        lines.push(format!("  {}: types=[{}]", kb.kb, tnames.join(", ")));
    }
    if s.kbs.len() > 5 {
        lines.push(format!(
            "  ... ({} more KBs in structuredContent)",
            s.kbs.len() - max_rows
        ));
    }
    lines.join("\n")
}

fn summarize_lint(l: &LintOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] lint checked={} errors={} warnings={}",
        l.library, l.checked_entries, l.error_count, l.warning_count
    )];
    if l.broken_links.total > 0 || l.summary {
        lines.push(format!(
            "  broken_links: total={} (missing={}, unqualified_cross_kb={}, ambiguous_cross_kb={})",
            l.broken_links.total,
            l.broken_links.missing,
            l.broken_links.unqualified_cross_kb,
            l.broken_links.ambiguous_cross_kb
        ));
    }
    if l.summary {
        for (kb_name, kb_sum) in l.per_kb.iter().take(6) {
            lines.push(format!(
                "  kb {kb_name}: checked={} errors={} warnings={} broken_links={}",
                kb_sum.checked_entries,
                kb_sum.error_count,
                kb_sum.warning_count,
                kb_sum.broken_links.total
            ));
        }
        if l.per_kb.len() > 6 {
            lines.push(format!(
                "  ... (+{} more KBs in structuredContent)",
                l.per_kb.len() - 6
            ));
        }
        return lines.join("\n");
    }
    let max_rows = if l.findings.len() > 5 { 4 } else { 5 };
    for f in l.findings.iter().take(max_rows) {
        let sev = match f.severity {
            LintSeverity::Error => "ERROR",
            LintSeverity::Warning => "WARN",
        };
        let cls_tag = f
            .classification
            .map_or_else(String::new, |c| format!(" [{}]", c.as_str()));
        lines.push(format!(
            "  [{sev}] {} [{}]{cls_tag}: {}",
            f.path, f.rule, f.message
        ));
    }
    if l.findings.len() > 5 {
        lines.push(format!(
            "  ... ({} more findings in structuredContent)",
            l.findings.len() - max_rows
        ));
    }
    lines.join("\n")
}

fn first_line_preview(raw: &str, max_chars: usize) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(empty)");
    let mut out: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

fn ep_label(state: EpistemicState) -> &'static str {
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
