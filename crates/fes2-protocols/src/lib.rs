//! Compiled Rust `Protocol` trait seam and declarative slot-binding validators (ADR-0002).

use fes2_index::SqliteIndex;
use fes2_model::{
    ErrorCode, FesError, KbSchema, LintFinding, LintSeverity, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS,
    UNIVERSAL_REQUIRED_FIELDS,
};
use fes2_patch::ParsedEntry;

pub const KNOWN_PROTOCOLS: &[&str] = &[
    "temporal",
    "locatable",
    "claimable",
    "verifiable",
    "connective",
    "identifiable",
    "financial",
    "synthesizing",
];

/// Context passed to `Protocol::lint_entry` (`ADR-0006` <=6-arg struct pattern).
pub struct ProtocolLintContext<'a> {
    pub index: &'a SqliteIndex,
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
        "locatable" => &["lat", "lon", "place", "region"],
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
    index: &SqliteIndex,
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
                    findings.push(LintFinding {
                        kb: kb.to_owned(),
                        id: Some(id.to_owned()),
                        path: rel_path.to_owned(),
                        severity: LintSeverity::Error,
                        rule: "claimable_ready_gate".to_owned(),
                        message: format!(
                            "dispatchable item (status='{current_state}') is missing required section '## {req_heading}'"
                        ),
                    });
                }
            }
        }
    }
    findings
}

fn check_unresolved_blockers(
    index: &SqliteIndex,
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
) -> Vec<LintFinding> {
    let mut out = Vec::new();
    let settled: Vec<&str> = tspec
        .state_machine
        .as_ref()
        .map(|sm| sm.settled.iter().map(String::as_str).collect())
        .unwrap_or_else(|| vec!["done", "retired", "wont_do"]);

    let blockers = parsed
        .fields
        .get("blocked_by")
        .and_then(serde_json::Value::as_array);
    let Some(arr) = blockers else {
        return out;
    };
    for item in arr.iter().filter_map(serde_json::Value::as_str) {
        if let Some(st) = index.scalar_field_value(kb, item, "status") {
            if !settled.contains(&st.as_str()) {
                out.push(LintFinding {
                    kb: kb.to_owned(),
                    id: Some(id.to_owned()),
                    path: rel_path.to_owned(),
                    severity: LintSeverity::Error,
                    rule: "claimable_ready_gate".to_owned(),
                    message: format!(
                        "dispatchable item has unresolved blocker '{item}' (status='{st}')"
                    ),
                });
            }
        }
    }
    out
}
