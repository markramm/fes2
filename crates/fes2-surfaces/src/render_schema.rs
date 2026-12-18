use crate::render_sanitize::{
    sanitize_terminal_inline as s_in, sanitize_terminal_multiline as s_ml,
};
use crate::render_schema_compact::compact_field_desc;
use fes2_model::{LintOutcome, LintSeverity, MigrateOutcome, SchemaOutcome};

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
            m.source, dest, m.dry_run, m.in_place, mode_flags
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
    for ch in &m.id_changes {
        lines.push(format!(
            "  id_change: {}:{} ({} -> {})",
            ch.kb, ch.path, ch.derived_id, ch.pinned_id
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
                    q.kb, q.path, q.line, q.from, q.to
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
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        lines.push(format!("  moved_fields: {}", pairs.join(", ")));
    }
    for (kb, fields) in &m.per_kb_moved_fields {
        let pairs: Vec<String> = fields.iter().map(|(k, v)| format!("{k}={v}")).collect();
        lines.push(format!("  moved_fields[{kb}]: {}", pairs.join(", ")));
    }
    if !m.rare_fields.is_empty() {
        let items: Vec<String> = m
            .rare_fields
            .iter()
            .map(|r| format!("{}:{}.{}({})", r.kb, r.entry_type, r.field, r.count))
            .collect();
        lines.push(format!("  rare_fields: {}", items.join(", ")));
    }
}

pub(crate) fn render_lint_text(l: &LintOutcome) -> String {
    let unrd = if l.unreadable_kbs.is_empty() {
        String::new()
    } else {
        let names: Vec<&str> = l.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        format!(" unreadable=[{}]", names.join(", "))
    };
    let mut lines = vec![format!(
        "[{}] checked={} errors={} warnings={}{unrd}",
        l.library, l.checked_entries, l.error_count, l.warning_count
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
                    "  kb {kb_name}: checked={} errors={} warnings={} broken_links(total={}, missing={}, unqualified_cross_kb={}, ambiguous_cross_kb={})",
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
    lines.join("\n")
}

pub(crate) fn render_schema_text(s: &SchemaOutcome, compact: bool) -> String {
    let mut lines = vec![format!("library: {}", s.library)];
    let mut any_collapsed = false;
    for kb in &s.kbs {
        lines.push(format!("kb: {}", s_in(&kb.kb)));
        if let Some(desc) = &kb.description {
            lines.push(format!("  description: {}", s_in(desc)));
        }
        lines.push("  types:".to_owned());
        for (tname, tsum) in &kb.types {
            if render_type_summary(&mut lines, tname, tsum, compact) {
                any_collapsed = true;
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
    if compact && any_collapsed {
        lines.push(
            "  (compact summary: pass --verbose or -t <type> to expand full enum/object definitions)"
                .to_owned(),
        );
    }
    lines.join("\n")
}

fn is_priority_schema_field(fname: &str, fdesc: &str, tsum: &fes2_model::KbTypeSummary) -> bool {
    let is_sm_field = tsum
        .state_machine
        .as_ref()
        .is_some_and(|sm| sm.field == fname);
    let is_required = fdesc.ends_with(" (required)") || fdesc.contains(" (required) (protocol:");
    let is_protocol = fdesc.contains("(protocol:");
    is_sm_field || is_required || is_protocol
}

fn render_type_summary(
    lines: &mut Vec<String>,
    tname: &str,
    tsum: &fes2_model::KbTypeSummary,
    compact: bool,
) -> bool {
    let mut priority_fields = Vec::new();
    let mut optional_fields = Vec::new();
    let mut any_collapsed = false;
    for (fk, fv) in &tsum.fields {
        let rendered_val = if compact {
            let (short, col) = compact_field_desc(fv);
            any_collapsed |= col;
            short
        } else {
            fv.clone()
        };
        let entry = format!("{}:{}", s_in(fk), s_in(&rendered_val));
        if is_priority_schema_field(fk, fv, tsum) {
            priority_fields.push(entry);
        } else {
            optional_fields.push(entry);
        }
    }
    let total_fields = priority_fields.len() + optional_fields.len();
    if total_fields == 0 {
        lines.push(format!("    - {tname}: (base fields only)"));
    } else if !priority_fields.is_empty() && !optional_fields.is_empty() && total_fields > 6 {
        lines.push(format!("    - {tname}:"));
        lines.push(format!(
            "      required/protocol: {}",
            priority_fields.join(", ")
        ));
        lines.push(format!("      optional: {}", optional_fields.join(", ")));
    } else {
        priority_fields.extend(optional_fields);
        lines.push(format!("    - {tname}: {}", priority_fields.join(", ")));
    }
    if !tsum.aliases.is_empty() {
        lines.push(format!("      aliases: [{}]", tsum.aliases.join(", ")));
    }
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
        if !sm.state_requirements.is_empty() {
            lines.push("      state_requirements:".to_owned());
            for (state, reqs) in &sm.state_requirements {
                let desc: Vec<String> = reqs
                    .iter()
                    .map(|r| {
                        let base = if !r.any_item_matches.is_empty() {
                            let pairs: Vec<String> = r
                                .any_item_matches
                                .iter()
                                .map(|(k, v)| format!("{k}={v}"))
                                .collect();
                            format!("{}[any: {}]", r.path, pairs.join(", "))
                        } else if r.non_empty {
                            format!("{} (non-empty)", r.path)
                        } else {
                            format!("{} (present)", r.path)
                        };
                        match r
                            .message
                            .as_deref()
                            .map(str::trim)
                            .filter(|m| !m.is_empty())
                        {
                            Some(msg) => format!("{base} — {}", s_in(msg)),
                            None => base,
                        }
                    })
                    .collect();
                lines.push(format!("        {state}: [{}]", desc.join(", ")));
            }
        }
    }
    if let Some(dedupe) = &tsum.unique_while_open {
        let settled = dedupe.effective_settled_states(tsum.state_machine.as_ref());
        if settled.is_empty() {
            lines.push(format!("      unique_while_open: {}", dedupe.path));
        } else {
            lines.push(format!(
                "      unique_while_open: {} (settled: [{}])",
                dedupe.path,
                settled.join(", ")
            ));
        }
    }
    any_collapsed
}

pub(crate) fn render_cache_gc_text(c: &fes2_model::CacheGcOutcome) -> String {
    let mode = if c.dry_run { " (dry-run)" } else { "" };
    let verb = if c.dry_run { "would remove" } else { "removed" };
    let mut lines = vec![format!(
        "cache gc{mode}: {} — scanned={} kept={} {verb}={} ({} files, {} bytes)",
        c.cache_dir, c.scanned_dbs, c.kept_dbs, c.removed_dbs, c.removed_files, c.reclaimed_bytes
    )];
    for item in &c.removed {
        lines.push(format!(
            "  - {} ({} bytes; missing roots: {})",
            item.path,
            item.bytes,
            item.missing_roots.join(", ")
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::render_schema_text;
    use crate::cli_args::OutputFormat;
    use crate::mcp_summary::summarize_outcome_for_mcp;
    use crate::render::render_outcome;
    use fes2_model::{
        DedupeSpec, KbTypeSummary, Outcome, RetentionPolicy, SchemaKbDetail, SchemaOutcome,
        StateMachineSpec, StateRequirementSpec, StorageKind,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample_schema_outcome() -> SchemaOutcome {
        let mut reqs = BTreeMap::new();
        reqs.insert(
            "ready".to_owned(),
            vec![
                StateRequirementSpec {
                    path: "schedule.due_date".to_owned(),
                    non_empty: true,
                    message: Some("Due date required before ready".to_owned()),
                    any_item_matches: BTreeMap::new(),
                },
                StateRequirementSpec {
                    path: "claim.notes".to_owned(),
                    non_empty: false,
                    message: None,
                    any_item_matches: BTreeMap::new(),
                },
                StateRequirementSpec {
                    path: "verdicts".to_owned(),
                    non_empty: true,
                    message: None,
                    any_item_matches: BTreeMap::from([
                        ("pass".to_owned(), json!("fact_check")),
                        ("verdict".to_owned(), json!("holds")),
                    ]),
                },
            ],
        );
        let pitch_tsum = KbTypeSummary {
            description: Some("Pitch packet".into()),
            aliases: Vec::new(),
            fields: BTreeMap::from([
                ("status".to_owned(), "select[draft|ready|done]".to_owned()),
                (
                    "schedule".to_owned(),
                    "Object{due_date:Date (required), window:select[am|pm]}".to_owned(),
                ),
                (
                    "verdicts".to_owned(),
                    "List[Object{pass:Text (required), verdict:select[holds|fails] (required)}]"
                        .to_owned(),
                ),
            ]),
            states: vec!["draft".into(), "ready".into(), "done".into()],
            state_machine: Some(StateMachineSpec {
                field: "status".into(),
                initial: "draft".into(),
                settled: vec!["done".into()],
                states: vec!["draft".into(), "ready".into(), "done".into()],
                transitions: Vec::new(),
                state_requirements: reqs,
            }),
            unique_while_open: Some(DedupeSpec {
                path: "ask.dedupe".into(),
                settled_states: Vec::new(),
            }),
        };
        let note_tsum = KbTypeSummary {
            description: None,
            aliases: Vec::new(),
            fields: BTreeMap::from([("extra_meta".to_owned(), "Object".to_owned())]),
            states: Vec::new(),
            state_machine: None,
            unique_while_open: Some(DedupeSpec {
                path: "note.dedupe".into(),
                settled_states: Vec::new(),
            }),
        };
        SchemaOutcome {
            library: "lib".into(),
            kbs: vec![SchemaKbDetail {
                kb: "editorial".into(),
                description: None,
                storage: StorageKind::default(),
                retention: RetentionPolicy::default(),
                relations: BTreeMap::new(),
                types: BTreeMap::from([("note".into(), note_tsum), ("pitch".into(), pitch_tsum)]),
                context: BTreeMap::new(),
                orient_profiles: Vec::new(),
                orient_profile_details: BTreeMap::new(),
            }],
        }
    }

    #[test]
    fn renders_state_requirements_and_unique_while_open() {
        let out = render_schema_text(&sample_schema_outcome(), false);
        assert!(out.contains("state_requirements:"), "{out}");
        assert!(
            out.contains(
                "ready: [schedule.due_date (non-empty) — Due date required before ready, claim.notes (present), verdicts[any: pass=\"fact_check\", verdict=\"holds\"]]"
            ),
            "{out}"
        );
        assert!(
            out.contains("schedule:Object{due_date:Date (required), window:select[am|pm]}"),
            "{out}"
        );
        assert!(
            out.contains(
                "verdicts:List[Object{pass:Text (required), verdict:select[holds|fails] (required)}]"
            ),
            "{out}"
        );
        assert!(
            out.contains("unique_while_open: ask.dedupe (settled: [done])"),
            "{out}"
        );
        assert!(out.contains("unique_while_open: note.dedupe\n"), "{out}");
    }

    #[test]
    fn json_and_mcp_schema_summaries_expose_state_requirements_nested_shapes_and_dedupe() {
        let schema = sample_schema_outcome();
        let outcome = Outcome::Schema(schema);
        let json_raw = render_outcome(&outcome, OutputFormat::Json);
        let parsed: serde_json::Value = serde_json::from_str(&json_raw).expect("valid schema json");
        let pitch = &parsed["kbs"][0]["types"]["pitch"];
        assert_eq!(
            pitch["fields"]["schedule"],
            json!("Object{due_date:Date (required), window:select[am|pm]}")
        );
        assert_eq!(
            pitch["fields"]["verdicts"],
            json!("List[Object{pass:Text (required), verdict:select[holds|fails] (required)}]")
        );
        assert_eq!(
            pitch["state_machine"]["state_requirements"]["ready"][2]["any_item_matches"],
            json!({"pass": "fact_check", "verdict": "holds"})
        );
        assert_eq!(pitch["unique_while_open"]["path"], json!("ask.dedupe"));

        let mcp_text = summarize_outcome_for_mcp(&outcome);
        assert!(mcp_text.contains("[lib] schema kbs=1"), "{mcp_text}");
        assert!(
            mcp_text.contains("editorial: types=[note, pitch]"),
            "{mcp_text}"
        );
    }
}
