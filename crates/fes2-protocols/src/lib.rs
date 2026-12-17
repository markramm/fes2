//! Compiled Rust `Protocol` trait seam and declarative slot-binding validators (ADR-0002).

use fes2_model::{
    ErrorCode, FesError, KbSchema, LintFinding, LintSeverity, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
};
use fes2_patch::ParsedEntry;

pub mod project;
mod project_connective;
mod project_helpers;

pub use project::{
    project_entry_protocols, project_entry_protocols_with_context,
    project_entry_protocols_with_policy, AliasRow, EdgeRow, HubSpokeRow, IdentifierRow,
    LocationRow, ProtocolProjections, QuantityRow, TemporalRow, VerificationEvalContext,
    VerificationRow,
};
pub use project_helpers::{
    is_kb_self_citation_ref, is_kb_self_citation_ref_with_kbs, is_promoting_verification,
    is_promoting_verification_with_kbs, normalize_address, parse_temporal_bounds,
};

pub const KNOWN_PROTOCOLS: &[&str] = &[
    "temporal",
    "locatable",
    "claimable",
    "verifiable",
    "connective",
    "identifiable",
    "financial",
    "quantifiable",
    "synthesizing",
];

/// Read-only index lookup abstraction so `fes2-protocols` stays decoupled from `fes2-index` (ADR-0006 §1).
pub trait LintIndexLookup {
    fn scalar_field_value(&self, kb: &str, id: &str, field: &str) -> Option<String>;
}

/// Context passed to `Protocol::lint_entry` (`ADR-0006` <=6-arg struct pattern).
pub struct ProtocolLintContext<'a> {
    pub index: &'a dyn LintIndexLookup,
    pub kb: &'a str,
    pub id: &'a str,
    pub rel_path: &'a str,
    pub type_spec: &'a TypeSpec,
    pub parsed: &'a ParsedEntry,
}

/// Four-seam Protocol contract (ADR-0002 §2).
pub trait Protocol {
    fn name(&self) -> &'static str;
    fn validate_binding(
        &self,
        type_name: &str,
        type_spec: &TypeSpec,
        binding: &serde_yaml::Value,
    ) -> Result<(), FesError>;
    fn lint_entry(
        &self,
        ctx: &ProtocolLintContext<'_>,
        binding: &serde_yaml::Value,
    ) -> Vec<LintFinding>;
}

pub fn validate_schema_protocols(schema: &KbSchema) -> Result<(), FesError> {
    for (type_name, tspec) in &schema.types {
        for (proto_name, binding) in &tspec.protocols {
            if !KNOWN_PROTOCOLS.contains(&proto_name.as_str()) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' binds unknown protocol '{proto_name}'; known protocols: {}",
                        KNOWN_PROTOCOLS.join(", ")
                    ),
                ));
            }
            validate_slot_references(type_name, tspec, proto_name, binding)?;
        }
    }
    Ok(())
}

fn validate_slot_references(
    type_name: &str,
    tspec: &TypeSpec,
    proto_name: &str,
    binding: &serde_yaml::Value,
) -> Result<(), FesError> {
    let Some(map) = binding.as_mapping() else {
        return Ok(());
    };
    let field_slots: &[&str] = match proto_name {
        "temporal" => &["point", "start", "end"],
        "locatable" => &[
            "lat",
            "lon",
            "place",
            "country",
            "region",
            "subregion",
            "code",
            "state",
            "fips",
            "address",
        ],
        "claimable" => &[
            "state",
            "assignee",
            "priority",
            "rank",
            "blocked_by",
            "parked_awaiting",
            "retest_after",
        ],
        _ => &[],
    };
    for slot in field_slots {
        let key = serde_yaml::Value::String((*slot).to_owned());
        if let Some(val) = map.get(&key).and_then(serde_yaml::Value::as_str) {
            let declared = tspec.fields.contains_key(val)
                || UNIVERSAL_REQUIRED_FIELDS.contains(&val)
                || UNIVERSAL_OPTIONAL_FIELDS.contains(&val);
            if !declared {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' protocol '{proto_name}' slot '{slot}' binds undeclared field '{val}'"
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Evaluates declarative `claimable` ready-gates during `fes2 lint` (e.g., `has_section:Acceptance Criteria`, `no_unresolved_blockers`).
pub fn lint_protocol_gates(
    index: &dyn LintIndexLookup,
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
) -> Vec<LintFinding> {
    let mut findings = Vec::new();
    let Some(claimable) = tspec
        .protocols
        .get("claimable")
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return findings;
    };
    let state_field = claimable
        .get(serde_yaml::Value::String("state".into()))
        .and_then(serde_yaml::Value::as_str)
        .unwrap_or("status");
    let current_state = parsed
        .fields
        .get(state_field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let dispatchable: Vec<&str> = claimable
        .get(serde_yaml::Value::String("dispatchable_states".into()))
        .and_then(serde_yaml::Value::as_sequence)
        .map(|seq| seq.iter().filter_map(serde_yaml::Value::as_str).collect())
        .unwrap_or_else(|| vec!["accepted"]);

    if !dispatchable.contains(&current_state) {
        return findings;
    }

    let gates = claimable
        .get(serde_yaml::Value::String("board".into()))
        .and_then(serde_yaml::Value::as_mapping)
        .and_then(|b| b.get(serde_yaml::Value::String("gates".into())))
        .and_then(serde_yaml::Value::as_mapping)
        .and_then(|g| g.get(serde_yaml::Value::String("ready".into())))
        .and_then(serde_yaml::Value::as_sequence);

    if let Some(ready_gates) = gates {
        for gate_val in ready_gates {
            let Some(gate_str) = gate_val.as_str() else {
                continue;
            };
            if gate_str == "no_unresolved_blockers" {
                findings.extend(check_unresolved_blockers(
                    index, kb, id, rel_path, tspec, parsed,
                ));
            } else if let Some(req_heading) = gate_str.strip_prefix("has_section:") {
                let slug = fes2_model::EntryId::slugify(req_heading);
                let has_heading = parsed
                    .headings
                    .iter()
                    .any(|h| h.slug == slug || h.title.eq_ignore_ascii_case(req_heading));
                if !has_heading {
                    findings.push(LintFinding::new(
                        kb,
                        Some(id.to_owned()),
                        rel_path,
                        LintSeverity::Error,
                        "claimable_ready_gate",
                        format!(
                            "dispatchable item (status='{current_state}') is missing required section '## {req_heading}'"
                        ),
                    ));
                }
            }
        }
    }
    findings
}

fn check_unresolved_blockers(
    index: &dyn LintIndexLookup,
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
) -> Vec<LintFinding> {
    let mut out = Vec::new();
    let claimable = tspec
        .protocols
        .get("claimable")
        .and_then(serde_yaml::Value::as_mapping);
    let default_state = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let state_field = claimable
        .and_then(|c| c.get(serde_yaml::Value::String("state".into())))
        .and_then(serde_yaml::Value::as_str)
        .unwrap_or(default_state);
    let blocked_by_field = claimable
        .and_then(|c| c.get(serde_yaml::Value::String("blocked_by".into())))
        .and_then(serde_yaml::Value::as_str)
        .unwrap_or("blocked_by");
    let settled: Vec<&str> = tspec
        .state_machine
        .as_ref()
        .map(|sm| sm.settled.iter().map(String::as_str).collect())
        .unwrap_or_else(|| vec!["done", "retired", "wont_do"]);

    let blockers = parsed
        .fields
        .get(blocked_by_field)
        .and_then(serde_json::Value::as_array);
    let Some(arr) = blockers else {
        return out;
    };
    for item in arr.iter().filter_map(serde_json::Value::as_str) {
        let (target_kb, target_id) = fes2_model::split_entry_ref(item);
        let lookup_kb = target_kb.unwrap_or(kb);
        if let Some(st) = index.scalar_field_value(lookup_kb, target_id, state_field) {
            if !settled.contains(&st.as_str()) {
                out.push(LintFinding::new(
                    kb,
                    Some(id.to_owned()),
                    rel_path,
                    LintSeverity::Error,
                    "claimable_ready_gate",
                    format!("dispatchable item has unresolved blocker '{item}' (status='{st}')"),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{lint_protocol_gates, validate_schema_protocols, LintIndexLookup};
    use fes2_model::KbSchema;
    use fes2_patch::parse_entry;
    use std::collections::BTreeMap;

    struct MockLookup {
        fields: BTreeMap<(String, String, String), String>,
    }

    impl LintIndexLookup for MockLookup {
        fn scalar_field_value(&self, kb: &str, id: &str, field: &str) -> Option<String> {
            self.fields
                .get(&(kb.to_owned(), id.to_owned(), field.to_owned()))
                .cloned()
        }
    }

    #[test]
    fn validates_protocol_slot_bindings_against_schema() {
        let valid_yaml = concat!(
            "version: 2\n",
            "name: test\n",
            "types:\n",
            "  event:\n",
            "    protocols:\n",
            "      temporal: { point: happened_on }\n",
            "    fields:\n",
            "      happened_on: { type: date }\n",
        );
        let schema = KbSchema::parse_yaml(valid_yaml).unwrap();
        assert!(validate_schema_protocols(&schema).is_ok());

        let bad_slot = concat!(
            "version: 2\n",
            "name: test\n",
            "types:\n",
            "  event:\n",
            "    protocols:\n",
            "      temporal: { point: missing_field }\n",
            "    fields: {}\n",
        );
        let bad_schema = KbSchema::parse_yaml(bad_slot).unwrap();
        assert!(validate_schema_protocols(&bad_schema).is_err());
    }

    #[test]
    fn evaluates_claimable_ready_gates_using_lookup_trait() {
        let yaml = concat!(
            "version: 2\n",
            "name: sw\n",
            "relations:\n",
            "  blocked_by: { inverse: blocks }\n",
            "types:\n",
            "  backlog_item:\n",
            "    protocols:\n",
            "      claimable:\n",
            "        state: status\n",
            "        dispatchable_states: [accepted]\n",
            "        board:\n",
            "          gates:\n",
            "            ready: [no_unresolved_blockers, \"has_section:Acceptance Criteria\"]\n",
            "    state_machine:\n",
            "      field: status\n",
            "      initial: proposed\n",
            "      settled: [done]\n",
            "      states: [proposed, accepted, done]\n",
            "    fields:\n",
            "      status: { type: select, options: [proposed, accepted, done] }\n",
            "      blocked_by: { type: ref_list, target_types: [backlog_item], inverse: blocks }\n",
        );
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        let tspec = schema.types.get("backlog_item").unwrap();

        let md = concat!(
            "---\n",
            "id: task-2\n",
            "title: Task 2\n",
            "type: backlog_item\n",
            "status: accepted\n",
            "blocked_by: [task-1]\n",
            "---\n\n",
            "No acceptance section yet.\n",
        );
        let parsed = parse_entry(md).unwrap();
        let mut fields = BTreeMap::new();
        fields.insert(
            ("sw".into(), "task-1".into(), "status".into()),
            "proposed".into(),
        );
        let lookup = MockLookup { fields };
        let findings = lint_protocol_gates(&lookup, "sw", "task-2", "task-2.md", tspec, &parsed);
        assert_eq!(findings.len(), 2);
        assert!(findings.iter().all(|f| f.rule == "claimable_ready_gate"));
    }

    #[test]
    fn lint_protocol_gates_honors_cross_kb_blockers_and_custom_slot_names() {
        let yaml = concat!(
            "version: 2\n",
            "name: sw\n",
            "relations:\n",
            "  prereqs: { inverse: unlocks }\n",
            "types:\n",
            "  errand:\n",
            "    protocols:\n",
            "      claimable:\n",
            "        state: readiness\n",
            "        blocked_by: prereqs\n",
            "        dispatchable_states: [ready]\n",
            "        board: { gates: { ready: [no_unresolved_blockers] } }\n",
            "    state_machine:\n",
            "      field: readiness\n",
            "      initial: draft\n",
            "      settled: [done]\n",
            "      states: [draft, ready, done]\n",
            "    fields:\n",
            "      readiness: { type: select, options: [draft, ready, done] }\n",
            "      prereqs: { type: ref_list, target_types: [errand, \"other:errand\"], inverse: unlocks }\n",
        );
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        let tspec = schema.types.get("errand").unwrap();
        let md = concat!(
            "---\n",
            "id: work-1\n",
            "title: Work 1\n",
            "type: errand\n",
            "readiness: ready\n",
            "prereqs: [\"other:dep-1\"]\n",
            "---\n\n",
            "Body.\n",
        );
        let parsed = parse_entry(md).unwrap();
        let mut fields = BTreeMap::new();
        fields.insert(
            ("other".into(), "dep-1".into(), "readiness".into()),
            "draft".into(),
        );
        let lookup = MockLookup { fields };
        let findings = lint_protocol_gates(&lookup, "sw", "work-1", "work-1.md", tspec, &parsed);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("other:dep-1"));
    }
}
