//! Checks the protocol bindings each type declares in `kb.yaml` against that type's fields,
//! evaluates `claimable` ready-gates for lint, and projects an entry's frontmatter into the rows
//! the index stores for each protocol. See ADR-0002.

use fes2_model::{
    param_bounds::rank_suggestions, ErrorCode, FesError, FieldType, KbSchema, LintFinding,
    LintSeverity, TypeSpec, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
use fes2_patch::ParsedEntry;

pub mod project;

pub use project::normalize::{normalize_address, parse_temporal_bounds};
pub use project::verification::{
    is_kb_self_citation_ref, is_kb_self_citation_ref_with_kbs, is_migrated_meta_record,
    is_promoting_verification, is_promoting_verification_with_kbs, only_carries_moved_values,
    retires_superseded_record,
};
pub use project::{
    project_entry_protocols, project_entry_protocols_with_context,
    project_entry_protocols_with_policy, AliasRow, EdgeRow, HubSpokeRow, IdentifierRow,
    LocationRow, ProtocolProjections, QuantityRow, TemporalRow, VerificationEvalContext,
    VerificationRow,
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

/// The one index read lint gates need, as a trait so this crate does not depend on `fes2-index`.
pub trait LintIndexLookup {
    fn scalar_field_value(
        &self,
        kb: &str,
        id: &str,
        field: &str,
    ) -> Result<Option<String>, FesError>;
}

pub fn validate_schema_protocols(schema: &KbSchema) -> Result<(), FesError> {
    for (type_name, tspec) in &schema.types {
        if let Some(unknown_name) = tspec.protocols.unknown.keys().next() {
            let (best, ranked) = rank_suggestions(unknown_name, KNOWN_PROTOCOLS);
            let hint = best
                .map(|c| format!("; did you mean '{c}'?"))
                .unwrap_or_default();
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' binds unknown protocol '{unknown_name}'{hint}; known protocols: {}",
                    KNOWN_PROTOCOLS.join(", ")
                ),
            )
            .with_did_you_mean(ranked));
        }
        validate_typed_slot_references(type_name, tspec)?;
    }
    Ok(())
}

fn check_slot_declared(
    type_name: &str,
    tspec: &TypeSpec,
    proto_name: &str,
    slot: &str,
    field: &str,
) -> Result<(), FesError> {
    let declared = tspec.fields.contains_key(field)
        || UNIVERSAL_REQUIRED_FIELDS.contains(&field)
        || UNIVERSAL_OPTIONAL_FIELDS.contains(&field);
    if !declared {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' protocol '{proto_name}' slot '{slot}' binds undeclared field '{field}'"
            ),
        ));
    }
    Ok(())
}

fn check_each_field_shape(
    type_name: &str,
    tspec: &TypeSpec,
    proto_name: &str,
    field: &str,
) -> Result<(), FesError> {
    if let Some(fspec) = tspec.fields.get(field) {
        if !matches!(fspec.field_type, FieldType::List | FieldType::Any) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocol '{proto_name}' slot 'each' requires a list field, but '{field}' is declared as {:?}",
                    fspec.field_type
                ),
            ));
        }
    }
    Ok(())
}

fn check_scalar_slot_shape(
    type_name: &str,
    tspec: &TypeSpec,
    proto_name: &str,
    slot: &str,
    field: &str,
) -> Result<(), FesError> {
    if let Some(fspec) = tspec.fields.get(field) {
        if matches!(fspec.field_type, FieldType::List | FieldType::RefList) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocol '{proto_name}' scalar slot '{slot}' cannot bind list field '{field}' without 'each'"
                ),
            ));
        }
    }
    Ok(())
}

fn validate_typed_slot_references(type_name: &str, tspec: &TypeSpec) -> Result<(), FesError> {
    if let Some(t) = tspec.protocols.temporal.as_ref().filter(|b| b.is_mapping) {
        if let Some(each_field) = t.each.as_deref() {
            check_slot_declared(type_name, tspec, "temporal", "each", each_field)?;
            check_each_field_shape(type_name, tspec, "temporal", each_field)?;
        } else {
            for (slot, val) in [
                ("point", t.point.as_deref()),
                ("start", t.start.as_deref()),
                ("end", t.end.as_deref()),
            ] {
                if let Some(field) = val {
                    check_slot_declared(type_name, tspec, "temporal", slot, field)?;
                    check_scalar_slot_shape(type_name, tspec, "temporal", slot, field)?;
                }
            }
        }
    }
    if let Some(l) = tspec.protocols.locatable.as_ref().filter(|b| b.is_mapping) {
        for (slot, val) in [
            ("lat", l.lat.as_deref()),
            ("lon", l.lon.as_deref()),
            ("place", l.place.as_deref()),
            ("country", l.country.as_deref()),
            ("region", l.region.as_deref()),
            ("subregion", l.subregion.as_deref()),
            ("code", l.code.as_deref()),
            ("state", l.state.as_deref()),
            ("fips", l.fips.as_deref()),
            ("address", l.address.as_deref()),
        ] {
            if let Some(field) = val {
                check_slot_declared(type_name, tspec, "locatable", slot, field)?;
                check_scalar_slot_shape(type_name, tspec, "locatable", slot, field)?;
            }
        }
    }
    validate_quantity_and_claimable_slots(type_name, tspec)
}

fn validate_quantity_and_claimable_slots(
    type_name: &str,
    tspec: &TypeSpec,
) -> Result<(), FesError> {
    for (proto_name, qb_opt) in [
        ("quantifiable", &tspec.protocols.quantifiable),
        ("financial", &tspec.protocols.financial),
    ] {
        if let Some(qb) = qb_opt.as_ref().filter(|b| b.is_mapping) {
            for s in qb.inline.iter().chain(qb.entries.iter()) {
                if let Some(each_field) = s.each.as_deref() {
                    check_slot_declared(type_name, tspec, proto_name, "each", each_field)?;
                    check_each_field_shape(type_name, tspec, proto_name, each_field)?;
                } else {
                    for (slot, val) in [
                        ("value", s.value.as_deref()),
                        ("amount", s.amount.as_deref()),
                        ("unit", s.unit.as_deref()),
                        ("currency", s.currency.as_deref()),
                        ("kind", s.kind.as_deref()),
                        ("as_of", s.as_of.as_deref()),
                        ("period", s.period.as_deref()),
                        ("fiscal_year", s.fiscal_year.as_deref()),
                        ("denominator", s.denominator.as_deref()),
                    ] {
                        if let Some(field) = val {
                            check_scalar_slot_shape(type_name, tspec, proto_name, slot, field)?;
                        }
                    }
                }
            }
        }
    }
    if let Some(c) = tspec.protocols.claimable.as_ref().filter(|b| b.is_mapping) {
        for (slot, val) in [
            ("state", c.state.as_deref()),
            ("assignee", c.assignee.as_deref()),
            ("priority", c.priority.as_deref()),
            ("rank", c.rank.as_deref()),
            ("blocked_by", c.blocked_by.as_deref()),
            ("parked_awaiting", c.parked_awaiting.as_deref()),
            ("retest_after", c.retest_after.as_deref()),
            ("ask", c.ask.as_deref()),
            ("ask_for", c.ask_for.as_deref()),
            ("ask_kind", c.ask_kind.as_deref()),
            ("park_until", c.park_until.as_deref()),
        ] {
            if let Some(field) = val {
                check_slot_declared(type_name, tspec, "claimable", slot, field)?;
            }
        }
        for (ask_key, field) in &c.ask_fields {
            check_slot_declared(
                type_name,
                tspec,
                "claimable",
                &format!("ask_fields.{ask_key}"),
                field,
            )?;
        }
    }
    Ok(())
}

/// Evaluates the ready-gates a `claimable` binding declares, during `fes2 lint`: for example
/// `has_section:Acceptance Criteria` and `no_unresolved_blockers`.
pub fn lint_protocol_gates(
    index: &dyn LintIndexLookup,
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
) -> Result<Vec<LintFinding>, FesError> {
    let mut findings = Vec::new();
    let Some(claimable) = tspec.protocols.claimable.as_ref().filter(|c| c.is_mapping) else {
        return Ok(findings);
    };
    let state_field = claimable.state.as_deref().unwrap_or("status");
    let current_state = parsed
        .fields
        .get(state_field)
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let dispatchable: Vec<&str> = if claimable.dispatchable_states.is_empty() {
        vec!["accepted"]
    } else {
        claimable
            .dispatchable_states
            .iter()
            .map(String::as_str)
            .collect()
    };

    if !dispatchable.contains(&current_state) {
        return Ok(findings);
    }

    let Some(ready_gates) = claimable.board.as_ref().map(|b| &b.gates.ready) else {
        return Ok(findings);
    };

    for gate_str in ready_gates {
        if gate_str == "no_unresolved_blockers" {
            findings.extend(check_unresolved_blockers(
                index, kb, id, rel_path, tspec, parsed,
            )?);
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
    Ok(findings)
}

fn check_unresolved_blockers(
    index: &dyn LintIndexLookup,
    kb: &str,
    id: &str,
    rel_path: &str,
    tspec: &TypeSpec,
    parsed: &ParsedEntry,
) -> Result<Vec<LintFinding>, FesError> {
    let mut out = Vec::new();
    let claimable = tspec.protocols.claimable.as_ref().filter(|c| c.is_mapping);
    let default_state = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let state_field = claimable
        .and_then(|c| c.state.as_deref())
        .unwrap_or(default_state);
    let blocked_by_field = claimable
        .and_then(|c| c.blocked_by.as_deref())
        .unwrap_or("blocked_by");

    let blockers = parsed
        .fields
        .get(blocked_by_field)
        .and_then(serde_json::Value::as_array);
    let Some(arr) = blockers else {
        return Ok(out);
    };
    for item in arr.iter().filter_map(serde_json::Value::as_str) {
        let (target_kb, target_id) = fes2_model::split_entry_ref(item);
        let lookup_kb = target_kb.unwrap_or(kb);
        if let Some(st) = index.scalar_field_value(lookup_kb, target_id, state_field)? {
            if !tspec.is_status_settled(&st) {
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
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{lint_protocol_gates, validate_schema_protocols, LintIndexLookup};
    use fes2_model::{FesError, KbSchema};
    use fes2_patch::parse_entry;
    use std::collections::BTreeMap;

    struct MockLookup {
        fields: BTreeMap<(String, String, String), String>,
    }

    impl LintIndexLookup for MockLookup {
        fn scalar_field_value(
            &self,
            kb: &str,
            id: &str,
            field: &str,
        ) -> Result<Option<String>, FesError> {
            Ok(self
                .fields
                .get(&(kb.to_owned(), id.to_owned(), field.to_owned()))
                .cloned())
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
        let findings =
            lint_protocol_gates(&lookup, "sw", "task-2", "task-2.md", tspec, &parsed).unwrap();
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
        let findings =
            lint_protocol_gates(&lookup, "sw", "work-1", "work-1.md", tspec, &parsed).unwrap();
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("other:dep-1"));
    }
}
