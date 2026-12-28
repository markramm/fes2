//! Checks a type's `claimable` binding against the type itself: the states it names exist in
//! the state machine, a written-through assignee field holds a single value, and the default
//! lease TTL is in range.

use crate::error::{ErrorCode, FesError};
use crate::param_bounds::validate_lease_ttl_secs;
use crate::protocol_bindings::ClaimableBinding;
use crate::schema::{FieldType, TypeSpec};

pub(crate) fn validate_claimable_protocol(
    type_name: &str,
    tspec: &TypeSpec,
) -> Result<(), FesError> {
    let Some(claimable) = tspec.protocols.claimable.as_ref().filter(|c| c.is_mapping) else {
        return Ok(());
    };
    if let Some(first_err) = claimable.parse_errors.first() {
        return Err(first_err.to_fes_error(type_name));
    }
    validate_write_through_assignee_field(type_name, tspec, claimable)?;
    if let Some(val) = claimable.claimed_state.as_deref() {
        validate_state_in_state_machine(type_name, tspec, "claimed_state", val)?;
    }
    if let Some(val) = claimable.release_state.as_deref() {
        validate_state_in_state_machine(type_name, tspec, "release_state", val)?;
    }
    for item in &claimable.claimable_states {
        validate_state_in_state_machine(type_name, tspec, "claimable_states", item)?;
    }
    if let Some(ttl) = claimable.default_ttl_secs {
        validate_lease_ttl_secs(ttl).map_err(|err| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.default_ttl_secs invalid: {}",
                    err.message
                ),
            )
        })?;
    }
    Ok(())
}

fn is_scalar_assignee_field_type(ft: FieldType) -> bool {
    match ft {
        FieldType::Text | FieldType::Select | FieldType::Ref => true,
        FieldType::Number
        | FieldType::Boolean
        | FieldType::Date
        | FieldType::Timestamp
        | FieldType::Sequence
        | FieldType::List
        | FieldType::Object
        | FieldType::RefList
        | FieldType::Any => false,
    }
}

fn validate_write_through_assignee_field(
    type_name: &str,
    tspec: &TypeSpec,
    claimable: &ClaimableBinding,
) -> Result<(), FesError> {
    if !claimable.write_through {
        return Ok(());
    }
    let assignee_field = claimable.assignee.as_deref().unwrap_or("assignee");
    let Some(fspec) = tspec.fields.get(assignee_field) else {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' enables protocols.claimable.write_through=true, which requires scalar field '{assignee_field}' to be declared in types.{type_name}.fields"
            ),
        ));
    };
    if !is_scalar_assignee_field_type(fspec.field_type) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' enables protocols.claimable.write_through=true, but field '{assignee_field}' has incompatible type '{:?}' (expected scalar text, select, or ref)",
                fspec.field_type
            ),
        ));
    }
    Ok(())
}

fn validate_state_in_state_machine(
    type_name: &str,
    tspec: &TypeSpec,
    key: &str,
    value: &str,
) -> Result<(), FesError> {
    let Some(sm) = &tspec.state_machine else {
        return Ok(());
    };
    if sm.states.is_empty() {
        return Ok(());
    }
    if !sm.states.iter().any(|s| s.eq_ignore_ascii_case(value)) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' protocols.claimable.{key} references state '{value}' not declared in state_machine.states ({})",
                sm.states.join(", ")
            ),
        )
        .with_did_you_mean(sm.states.clone()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{ErrorCode, KbSchema};

    #[test]
    fn validates_write_through_ttl_reclaim_and_dispatch_exclusion_shapes() {
        let valid = r#"version: 2
name: cutover_rules
types:
  task:
    protocols:
      claimable:
        state: status
        write_through: true
        claimed_state: in_progress
        release_state: open
        default_ttl_secs: 5400
        claimable_states: [open, in_progress]
        allow_reclaim_in_progress: true
        exclude_id_prefixes: [epic-, container-]
        exclude_types: [epic]
        exclude_assignees: [alice, "conductor:*", "*-conductor:*"]
        exclude_if_present: [parked_awaiting, human_step]
        exclude_blocked: true
        exclude_fields:
          kind: [epic, container]
          human_only: [true]
          manual: true
          tier: 0
        ask_fields:
          for: assignee
          kind: ask_kind
          park_until: park_until
    fields:
      status: { type: select, options: [open, in_progress, done] }
      assignee: { type: text }
"#;
        assert!(KbSchema::parse_yaml(valid).is_ok());

        for (bad_fragment, expected_msg) in [
            (
                "exclude_assignee: [alice]",
                "unknown key 'exclude_assignee'",
            ),
            ("write_through: true", "requires scalar field 'assignee'"),
            ("write_through: \"yes\"", "write_through"),
            ("allow_reclaim_in_progress: 1", "allow_reclaim_in_progress"),
            ("claimed_state: \"\"", "claimed_state"),
            ("release_state: \"   \"", "release_state"),
            ("default_ttl_secs: 0", "default_ttl_secs"),
            ("default_ttl_secs: -10", "default_ttl_secs"),
            ("default_ttl_secs: \"3600\"", "default_ttl_secs"),
            ("claimable_states: open", "claimable_states"),
            ("claimable_states: [\"\"]", "claimable_states"),
            ("exclude_id_prefixes: epic-", "exclude_id_prefixes"),
            ("exclude_id_prefixes: [\"\"]", "exclude_id_prefixes"),
            ("exclude_types: epic", "exclude_types"),
            ("exclude_types: [\"\"]", "exclude_types"),
            ("exclude_assignees: human", "exclude_assignees"),
            ("exclude_if_present: human_step", "exclude_if_present"),
            ("exclude_if_present: [\"\"]", "exclude_if_present"),
            ("exclude_blocked: \"true\"", "exclude_blocked"),
            ("exclude_fields: [epic]", "exclude_fields"),
            ("exclude_fields: { kind: [] }", "exclude_fields.kind"),
            (
                "exclude_fields: { kind: { nested: 1 } }",
                "exclude_fields.kind",
            ),
            ("ask: \"\"", "ask"),
            ("parked_awaiting: \"   \"", "parked_awaiting"),
            ("retest_after: \"\"", "retest_after"),
            ("ask_for: \"\"", "ask_for"),
            ("ask_fields: [assignee]", "ask_fields"),
            ("ask_fields: { bogus: assignee }", "unknown key 'bogus'"),
        ] {
            let yaml = format!(
                "version: 2\nname: bad_kb\ntypes:\n  task:\n    protocols:\n      claimable:\n        {bad_fragment}\n    fields:\n      status: {{ type: text }}\n"
            );
            let err = KbSchema::parse_yaml(&yaml).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "{bad_fragment}");
            assert!(
                err.message.contains(expected_msg),
                "bad={bad_fragment}, got={}",
                err.message
            );
        }
    }
}
