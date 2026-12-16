use fes2_model::{LintOutcome, LintSeverity, MigrateOutcome, SchemaOutcome};

pub(crate) fn render_migrate_text(m: &MigrateOutcome) -> String {
    let dest = m.output_dir.as_deref().unwrap_or(if m.in_place {
        "(in-place)"
    } else {
        "(dry-run)"
    });
    let mode_tag = if m.pin_ids { ", pin_ids=true" } else { "" };
    let mut lines = vec![
        format!(
            "migrate {} -> {} (dry_run={}, in_place={}{})",
            m.source, dest, m.dry_run, m.in_place, mode_tag
        ),
        format!(
            "  scanned={} migrated={} meta_records={} kbs=[{}]",
            m.files_scanned,
            m.entries_migrated,
            m.meta_records_written,
            m.kbs_migrated.join(", ")
        ),
    ];
    if m.pin_ids || m.ids_pinned > 0 || m.ids_preserved > 0 {
        lines.push(format!(
            "  ids_pinned={} ids_preserved={}",
            m.ids_pinned, m.ids_preserved
        ));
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
    for diff in &m.diffs {
        lines.push(String::new());
        lines.push(diff.trim_end().to_owned());
    }
    for w in &m.warnings {
        lines.push(format!("  warning: {w}"));
    }
    for s in &m.skipped {
        lines.push(format!("  skipped: {s}"));
    }
    lines.join("\n")
}

pub(crate) fn render_lint_text(l: &LintOutcome) -> String {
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
            "  [{sev}] {}:{} ({}) [{}]: {}",
            f.kb,
            f.path,
            f.id.as_deref().unwrap_or("-"),
            f.rule,
            f.message
        ));
    }
    if l.truncated {
        lines.push("  ... (truncated; pass higher --limit or narrow --rule)".to_owned());
    }
    lines.join("\n")
}

pub(crate) fn render_schema_text(s: &SchemaOutcome) -> String {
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
                lines.push(format!("      states: [{}]", tsum.states.join(", ")));
            }
            if let Some(sm) = &tsum.state_machine {
                if !sm.settled.is_empty() {
                    lines.push(format!("      settled: [{}]", sm.settled.join(", ")));
                }
                if !sm.transitions.is_empty() {
                    lines.push("      transitions:".to_owned());
                    for tr in &sm.transitions {
                        let mut rule = format!("        {} -> [{}]", tr.from, tr.to.join(", "));
                        if tr.reason_required {
                            rule.push_str(" (reason required)");
                        }
                        lines.push(rule);
                    }
                }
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
        if !kb.orient_profile_details.is_empty() {
            lines.push("  orient_profiles:".to_owned());
            for (pname, pspec) in &kb.orient_profile_details {
                let sec_names: Vec<&str> = pspec.sections.iter().map(|s| s.name.as_str()).collect();
                lines.push(format!(
                    "    - {pname}: budget={} words, sections=[{}]",
                    pspec.budget_words,
                    sec_names.join(", ")
                ));
            }
        } else if !kb.orient_profiles.is_empty() {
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
