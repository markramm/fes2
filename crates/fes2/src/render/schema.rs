//! Text output for `fes schema`: each type with its fields, states, relations and protocols.

use crate::render::sanitize::sanitize_terminal_inline as s_in;
use crate::render::schema_compact::compact_field_desc;
use fes2_model::{SchemaOutcome, StateMachineSpec};

fn join_s_in(items: &[String]) -> String {
    items.iter().map(|s| s_in(s)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn render_schema_text(s: &SchemaOutcome, compact: bool) -> String {
    let mut lines = vec![format!("library: {}", s_in(&s.library))];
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
                .map(|(k, v)| format!("{} ({})", s_in(k), s_in(v)))
                .collect();
            lines.push(format!("  relations: {}", rels.join(", ")));
        }
        if !kb.orient_profile_details.is_empty() {
            lines.push("  orient_profiles:".to_owned());
            for (pname, pspec) in &kb.orient_profile_details {
                let sec_names: Vec<String> = pspec.sections.iter().map(|s| s_in(&s.name)).collect();
                lines.push(format!(
                    "    - {}: budget={} words, sections=[{}]",
                    s_in(pname),
                    pspec.budget_words,
                    sec_names.join(", ")
                ));
            }
        } else if !kb.orient_profiles.is_empty() {
            lines.push(format!(
                "  orient_profiles: {}",
                join_s_in(&kb.orient_profiles)
            ));
        }
        if !kb.context.is_empty() {
            let ctxs: Vec<String> = kb
                .context
                .iter()
                .map(|(p, c)| format!("{}: {}", s_in(p), s_in(c)))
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

fn render_state_machine_summary(lines: &mut Vec<String>, sm: &StateMachineSpec) {
    if !sm.settled.is_empty() {
        lines.push(format!("      settled: [{}]", join_s_in(&sm.settled)));
    }
    if !sm.transitions.is_empty() {
        lines.push("      transitions:".to_owned());
        for tr in &sm.transitions {
            let mut rule = format!("        {} -> [{}]", s_in(&tr.from), join_s_in(&tr.to));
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
                    let path = s_in(&r.path);
                    let base = if !r.any_item_matches.is_empty() {
                        let pairs: Vec<String> = r
                            .any_item_matches
                            .iter()
                            .map(|(k, v)| format!("{}={}", s_in(k), s_in(&v.to_string())))
                            .collect();
                        format!("{path}[any: {}]", pairs.join(", "))
                    } else if r.non_empty {
                        format!("{path} (non-empty)")
                    } else {
                        format!("{path} (present)")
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
            lines.push(format!("        {}: [{}]", s_in(state), desc.join(", ")));
        }
    }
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
    let clean_tname = s_in(tname);
    let total_fields = priority_fields.len() + optional_fields.len();
    if total_fields == 0 {
        lines.push(format!("    - {clean_tname}: (base fields only)"));
    } else if !priority_fields.is_empty() && !optional_fields.is_empty() && total_fields > 6 {
        lines.push(format!("    - {clean_tname}:"));
        lines.push(format!(
            "      required/protocol: {}",
            priority_fields.join(", ")
        ));
        lines.push(format!("      optional: {}", optional_fields.join(", ")));
    } else {
        priority_fields.extend(optional_fields);
        lines.push(format!(
            "    - {clean_tname}: {}",
            priority_fields.join(", ")
        ));
    }
    if !tsum.aliases.is_empty() {
        lines.push(format!("      aliases: [{}]", join_s_in(&tsum.aliases)));
    }
    if !tsum.states.is_empty() {
        lines.push(format!("      states: [{}]", join_s_in(&tsum.states)));
    }
    if !tsum.meta_fields.is_empty() {
        lines.push(format!(
            "      meta_fields: [{}]",
            join_s_in(&tsum.meta_fields)
        ));
    }
    if let Some(sm) = &tsum.state_machine {
        render_state_machine_summary(lines, sm);
    }
    if let Some(protos) = tsum.protocols.as_ref() {
        crate::render::schema_protocols::render_type_protocols_summary(lines, protos);
    }
    if let Some(dedupe) = &tsum.unique_while_open {
        let settled = dedupe.effective_settled_states(tsum.state_machine.as_ref());
        let path = s_in(&dedupe.path);
        if settled.is_empty() {
            lines.push(format!("      unique_while_open: {path}"));
        } else {
            lines.push(format!(
                "      unique_while_open: {path} (settled: [{}])",
                join_s_in(settled)
            ));
        }
    }
    any_collapsed
}

#[cfg(test)]
mod tests {
    use super::render_schema_text;
    use crate::cli::args::OutputFormat;
    use crate::mcp::summary::summarize_outcome_for_mcp;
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
            protocols: None,
            meta_fields: Vec::new(),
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
            protocols: None,
            meta_fields: Vec::new(),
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
                refused_meta_fields: Vec::new(),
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
