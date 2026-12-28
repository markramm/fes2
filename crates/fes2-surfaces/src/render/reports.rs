//! Text output for the commands that report on a whole KB: `fes migrate`, `fes lint` and
//! `fes cache gc`.

use crate::render::sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use fes2_model::{LintOutcome, LintSeverity, MigrateOutcome};

fn join_s_in(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn render_migrate_text(m: &MigrateOutcome) -> String {
    let dest = m.output_dir.as_deref().unwrap_or(if m.in_place {
        "(in-place)"
    } else {
        "(dry-run)"
    });
    let mut mode_flags = String::new();
    if m.pin_ids {
        mode_flags.push_str(", pin_ids=true");
    }
    if m.qualify_cross_kb_links {
        mode_flags.push_str(", qualify_cross_kb_links=true");
    }
    let mut lines = vec![
        format!(
            "migrate {} -> {} (dry_run={}, in_place={}{})",
            s_in(&m.source),
            s_in(dest),
            m.dry_run,
            m.in_place,
            mode_flags
        ),
        format!(
            "  scanned={} migrated={} meta_records={} kbs=[{}]",
            m.files_scanned,
            m.entries_migrated,
            m.meta_records_written,
            join_s_in(&m.kbs_migrated)
        ),
    ];
    if m.pin_ids || m.ids_pinned > 0 || m.ids_preserved > 0 {
        lines.push(format!(
            "  ids_pinned={} ids_preserved={}",
            m.ids_pinned, m.ids_preserved
        ));
    }
    for ch in &m.id_changes {
        lines.push(format!(
            "  id_change: {}:{} ({} -> {})",
            s_in(&ch.kb),
            s_in(&ch.path),
            s_in(&ch.derived_id),
            s_in(&ch.pinned_id)
        ));
    }
    if m.types_normalized > 0 {
        lines.push(format!("  types_normalized={}", m.types_normalized));
    }
    if m.qualify_cross_kb_links
        || m.links_qualified > 0
        || m.links_ambiguous_skipped > 0
        || m.links_missing_skipped > 0
    {
        lines.push(format!(
            "  links_qualified={} links_ambiguous_skipped={} links_missing_skipped={}",
            m.links_qualified, m.links_ambiguous_skipped, m.links_missing_skipped
        ));
        if m.diffs.is_empty() {
            for q in &m.qualified_links {
                lines.push(format!(
                    "  qualified: {}:{} (L{}) [[{}]] -> [[{}]]",
                    s_in(&q.kb),
                    s_in(&q.path),
                    q.line,
                    s_in(&q.from),
                    s_in(&q.to)
                ));
            }
        }
    }
    if m.frontmatter_bytes_before > 0
        || m.frontmatter_bytes_after > 0
        || m.tier3_downgrades > 0
        || m.out_of_scope_links > 0
    {
        lines.push(format!(
            "  frontmatter_bytes: {} -> {} | relations_normalized={} yaml_aliases={} tier3_downgrades={} out_of_scope_links={}",
            m.frontmatter_bytes_before,
            m.frontmatter_bytes_after,
            m.relations_normalized,
            m.yaml_aliases_resolved,
            m.tier3_downgrades,
            m.out_of_scope_links
        ));
    }
    append_migrate_field_stats(m, &mut lines);
    for diff in &m.diffs {
        lines.push(String::new());
        lines.push(s_ml(diff.trim_end()));
    }
    for w in &m.warnings {
        lines.push(format!("  warning: {}", s_in(w)));
    }
    for s in &m.skipped {
        lines.push(format!("  skipped: {}", s_in(s)));
    }
    lines.join("\n")
}

fn append_migrate_field_stats(m: &MigrateOutcome, lines: &mut Vec<String>) {
    if !m.moved_fields.is_empty() {
        let pairs: Vec<String> = m
            .moved_fields
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!("  moved_fields: {}", pairs.join(", ")));
    }
    for (kb, fields) in &m.per_kb_moved_fields {
        let pairs: Vec<String> = fields
            .iter()
            .map(|(k, v)| format!("{}={v}", s_in(k)))
            .collect();
        lines.push(format!(
            "  moved_fields[{}]: {}",
            s_in(kb),
            pairs.join(", ")
        ));
    }
    if !m.rare_fields.is_empty() {
        let items: Vec<String> = m
            .rare_fields
            .iter()
            .map(|r| {
                format!(
                    "{}:{}.{}({})",
                    s_in(&r.kb),
                    s_in(&r.entry_type),
                    s_in(&r.field),
                    r.count
                )
            })
            .collect();
        lines.push(format!("  rare_fields: {}", items.join(", ")));
    }
}

pub(crate) fn render_lint_text(l: &LintOutcome) -> String {
    let unrd = if l.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = l.unreadable_kbs.iter().map(|u| s_in(&u.kb)).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] checked={} errors={} warnings={}{unrd}",
        s_in(&l.library),
        l.checked_entries,
        l.error_count,
        l.warning_count
    )];
    if l.summary || l.broken_links.total > 0 || l.truncated {
        if l.broken_links.total > 0 || l.summary {
            lines.push(format!(
                "  broken_links: total={} (missing={}, unqualified_cross_kb={}, ambiguous_cross_kb={})",
                l.broken_links.total,
                l.broken_links.missing,
                l.broken_links.unqualified_cross_kb,
                l.broken_links.ambiguous_cross_kb
            ));
        }
        for (kb_name, kb_sum) in &l.per_kb {
            if l.summary || kb_sum.broken_links.total > 0 || l.truncated {
                lines.push(format!(
                    "  kb {}: checked={} errors={} warnings={} broken_links(total={}, missing={}, unqualified_cross_kb={}, ambiguous_cross_kb={})",
                    s_in(kb_name),
                    kb_sum.checked_entries,
                    kb_sum.error_count,
                    kb_sum.warning_count,
                    kb_sum.broken_links.total,
                    kb_sum.broken_links.missing,
                    kb_sum.broken_links.unqualified_cross_kb,
                    kb_sum.broken_links.ambiguous_cross_kb
                ));
            }
        }
    }
    if l.summary {
        let total_findings = l.error_count + l.warning_count;
        if total_findings > 0 {
            lines.push(format!(
                "  (summary mode: {total_findings} finding(s) omitted; re-run without --summary for per-entry details)"
            ));
        }
        return lines.join("\n");
    }
    for f in &l.findings {
        let sev = match f.severity {
            LintSeverity::Error => "ERROR",
            LintSeverity::Warning => "WARN",
        };
        let cls_tag = f
            .classification
            .map_or_else(String::new, |c| format!(" [{}]", c.as_str()));
        lines.push(format!(
            "  [{sev}] {}:{} ({}) [{}]{cls_tag}: {}",
            s_in(&f.kb),
            s_in(&f.path),
            s_in(f.id.as_deref().unwrap_or("-")),
            s_in(&f.rule),
            s_in(&f.message)
        ));
        if let Some(hint) = &f.hint {
            lines.push(format!("    hint: {}", s_in(hint)));
        }
    }
    if l.truncated {
        lines.push("  ... (truncated; pass higher --limit or narrow --rule)".to_owned());
    }
    if l.has_grouped_findings() {
        lines.push("  (grouped by type and field; --ungrouped lists every entry)".to_owned());
    }
    lines.join("\n")
}

pub(crate) fn render_cache_gc_text(c: &fes2_model::CacheGcOutcome) -> String {
    let mode = if c.dry_run { " (dry-run)" } else { "" };
    let verb = if c.dry_run { "would remove" } else { "removed" };
    let mut lines = vec![format!(
        "cache gc{mode}: {} — scanned={} kept={} {verb}={} ({} files, {} bytes)",
        s_in(&c.cache_dir),
        c.scanned_dbs,
        c.kept_dbs,
        c.removed_dbs,
        c.removed_files,
        c.reclaimed_bytes
    )];
    for item in &c.removed {
        lines.push(format!(
            "  - {} ({} bytes; missing roots: {})",
            s_in(&item.path),
            item.bytes,
            join_s_in(&item.missing_roots)
        ));
    }
    lines.join("\n")
}
