use crate::cli_args::OutputFormat;
use crate::render_queue::{
    render_commit_text, render_lease_text, render_queue_board_text, render_queue_pulse_text,
    render_queue_ready_text,
};
use fes2_model::{
    EntryProjection, EpistemicState, FesError, LintOutcome, LintSeverity, MetaOutcome,
    MigrateOutcome, NeighborsOutcome, OrientOutcome, Outcome, QueryOutcome, SchemaOutcome,
    VerificationStatus,
};
use serde_json::json;

pub fn render_outcome(outcome: &Outcome, format: OutputFormat) -> String {
    render_outcome_with_opts(outcome, format, false)
}

pub fn render_outcome_with_opts(
    outcome: &Outcome,
    format: OutputFormat,
    hide_entry_fields: bool,
) -> String {
    match format {
        OutputFormat::Json => {
            serde_json::to_string_pretty(outcome).unwrap_or_else(|_| "{}".to_owned())
        }
        OutputFormat::Jsonl => render_jsonl_outcome(outcome),
        OutputFormat::Ids => render_ids_outcome(outcome),
        OutputFormat::Yaml => serde_yaml::to_string(outcome).unwrap_or_else(|_| "---\n".to_owned()),
        OutputFormat::Text => render_text_outcome(outcome, hide_entry_fields),
    }
}

fn join_jsonl<T: serde::Serialize>(items: &[T]) -> String {
    items
        .iter()
        .filter_map(|item| serde_json::to_string(item).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_jsonl_outcome(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Query(q) => join_jsonl(&q.hits),
        Outcome::Entries(entries) => join_jsonl(entries),
        Outcome::Neighbors(n) => join_jsonl(&n.edges),
        Outcome::Meta(m) => join_jsonl(&m.records),
        Outcome::QueueReady(r) => join_jsonl(&r.items),
        Outcome::Lint(l) => join_jsonl(&l.findings),
        other @ (Outcome::Init(_)
        | Outcome::Orient(_)
        | Outcome::Entry(_)
        | Outcome::Section(_)
        | Outcome::Write(_)
        | Outcome::Schema(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::Lease(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::Migrate(_)
        | Outcome::Sync(_)
        | Outcome::Health(_)) => serde_json::to_string(other).unwrap_or_else(|_| "{}".to_owned()),
    }
}

fn render_ids_outcome(outcome: &Outcome) -> String {
    match outcome {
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
        | Outcome::Schema(_)
        | Outcome::Lint(_)
        | Outcome::Feedback(_)
        | Outcome::QueueBoard(_)
        | Outcome::QueuePulse(_)
        | Outcome::Commit(_)
        | Outcome::Migrate(_)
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
        OutputFormat::Text | OutputFormat::Ids => {
            let mut out = format!("error[{:?}]: {}", err.code, err.message);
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
            out
        }
    }
}

fn epistemic_badge(state: EpistemicState) -> &'static str {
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

fn render_text_outcome(outcome: &Outcome, hide_entry_fields: bool) -> String {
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
            let mut out = format!(
                "[{}] {} -> {} [{}] (changed={}, hash={})",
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
            out
        }
        Outcome::Meta(m) => render_meta_text(m),
        Outcome::Neighbors(n) => render_neighbors_text(n),
        Outcome::Schema(s) => render_schema_text(s),
        Outcome::Lint(l) => render_lint_text(l),
        Outcome::Feedback(f) => format!("feedback recorded: {} ({})", f.path, f.slug),
        Outcome::QueueBoard(b) => render_queue_board_text(b),
        Outcome::QueueReady(r) => render_queue_ready_text(r),
        Outcome::Lease(l) => render_lease_text(l),
        Outcome::QueuePulse(p) => render_queue_pulse_text(p),
        Outcome::Commit(c) => render_commit_text(c),
        Outcome::Migrate(m) => render_migrate_text(m),
        Outcome::Sync(s) => format!(
            "[{}] synced [{}]: indexed={}, removed={}",
            s.library,
            s.kbs_synced.join(", "),
            s.files_indexed,
            s.files_removed
        ),
        Outcome::Health(h) => format!(
            "[{}] KBs=[{}] entries={} cache={}",
            h.library,
            h.kbs.join(", "),
            h.total_entries,
            h.cache_db_path
        ),
    }
}

fn render_orient_text(o: &OrientOutcome) -> String {
    let mut lines = vec![format!("library: {}", o.library)];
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
    if let Some(focal) = &o.focal_entry {
        lines.push(format!(
            "\n=== Focal Entry: {} [{}] ({}) ===",
            focal.entry_ref,
            epistemic_badge(focal.epistemic.state),
            focal.path
        ));
        lines.push(focal.body.trim().to_owned());
        if focal.body_truncated {
            lines.push("[body truncated — omit --max-lines for full body]".to_owned());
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
        }
    }
    if !o.left_out.is_empty() {
        lines.push(format!("\nleft_out: {} item(s)", o.left_out.len()));
    }
    lines.join("\n")
}

fn render_query_text(q: &QueryOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] match={:?} total={} searched=[{}]",
        q.library,
        q.match_verdict,
        q.total,
        q.searched.join(", ")
    )];
    for h in &q.hits {
        lines.push(format!(
            "  {} [{}] ({}) — {}",
            h.entry_ref,
            epistemic_badge(h.epistemic_state),
            h.entry_type,
            h.title
        ));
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
    lines.join("\n")
}

fn render_entry_text(e: &EntryProjection, hide_fields: bool) -> String {
    let mut lines = vec![
        format!(
            "[{}] {} ({}, type={}) [{}]",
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
    lines.push(String::new());
    lines.push(e.body.trim_end().to_owned());
    if e.body_truncated {
        lines.push("[body truncated — omit --max-lines for full body]".to_owned());
    }
    lines.join("\n")
}

fn render_migrate_text(m: &MigrateOutcome) -> String {
    let dest = m.output_dir.as_deref().unwrap_or(if m.in_place {
        "(in-place)"
    } else {
        "(dry-run)"
    });
    let mut lines = vec![
        format!(
            "migrate {} -> {} (dry_run={}, in_place={})",
            m.source, dest, m.dry_run, m.in_place
        ),
        format!(
            "  scanned={} migrated={} meta_records={} kbs=[{}]",
            m.files_scanned,
            m.entries_migrated,
            m.meta_records_written,
            m.kbs_migrated.join(", ")
        ),
    ];
    if m.frontmatter_bytes_before > 0 || m.frontmatter_bytes_after > 0 {
        lines.push(format!(
            "  frontmatter_bytes: {} -> {} | relations_normalized={} yaml_aliases={}",
            m.frontmatter_bytes_before,
            m.frontmatter_bytes_after,
            m.relations_normalized,
            m.yaml_aliases_resolved
        ));
    }
    for w in &m.warnings {
        lines.push(format!("  warning: {w}"));
    }
    for s in &m.skipped {
        lines.push(format!("  skipped: {s}"));
    }
    lines.join("\n")
}

fn render_meta_text(m: &MetaOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} epistemic=[{}] records={}",
        m.library,
        m.kb,
        m.id,
        epistemic_badge(m.epistemic.state),
        m.records.len()
    )];
    for item in &m.records {
        let status_label = match &item.verification_status {
            Some(VerificationStatus::Fresh) => " [FRESH]",
            Some(VerificationStatus::Stale { .. }) => " [STALE]",
            None => "",
        };
        lines.push(format!(
            "  - {} {} ({}){}: {}",
            item.record.kind.as_str(),
            item.record.target,
            item.record.author,
            status_label,
            item.record.note
        ));
    }
    lines.join("\n")
}

fn render_neighbors_text(n: &NeighborsOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] {}:{} ({} edges)",
        n.library,
        n.kb,
        n.id,
        n.edges.len()
    )];
    for e in &n.edges {
        let ep_str = e.epistemic_state.map_or("missing", epistemic_badge);
        lines.push(format!(
            "  {} --{}--> {}:{} [{}]",
            e.direction, e.relation, e.kb, e.id, ep_str
        ));
    }
    lines.join("\n")
}

fn render_lint_text(l: &LintOutcome) -> String {
    let mut lines = vec![format!(
        "[{}] checked={} errors={} warnings={}",
        l.library, l.checked_entries, l.error_count, l.warning_count
    )];
    for f in &l.findings {
        let sev = match f.severity {
            LintSeverity::Error => "ERROR",
            LintSeverity::Warning => "WARN",
        };
        lines.push(format!(
            "  [{sev}] {} ({}) [{}]: {}",
            f.path,
            f.id.as_deref().unwrap_or("-"),
            f.rule,
            f.message
        ));
    }
    lines.join("\n")
}

fn render_schema_text(s: &SchemaOutcome) -> String {
    let mut lines = vec![format!("library: {}", s.library)];
    for kb in &s.kbs {
        lines.push(format!("kb: {}", kb.kb));
        if let Some(desc) = &kb.description {
            lines.push(format!("  description: {desc}"));
        }
        lines.push("  types:".to_owned());
        for (tname, tsum) in &kb.types {
            let fields: Vec<String> = tsum
                .fields
                .iter()
                .map(|(fk, fv)| format!("{fk}:{fv}"))
                .collect();
            let fields_str = if fields.is_empty() {
                "(base fields only)".to_owned()
            } else {
                fields.join(", ")
            };
            lines.push(format!("    - {tname}: {fields_str}"));
            if !tsum.states.is_empty() {
                lines.push(format!("      states: [{}]", tsum.states.join(" -> ")));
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
        if !kb.orient_profiles.is_empty() {
            lines.push(format!(
                "  orient_profiles: {}",
                kb.orient_profiles.join(", ")
            ));
        }
        if !kb.context.is_empty() {
            let ctxs: Vec<String> = kb
                .context
                .iter()
                .map(|(p, c)| format!("{p}: {c}"))
                .collect();
            lines.push(format!("  context: {}", ctxs.join("; ")));
        }
    }
    lines.join("\n")
}
