use crate::error::{ErrorCode, FesError};
use crate::param_bounds::validate_lease_ttl_secs;
use crate::schema::TypeSpec;

const ALLOWED_BOARD_GATE_KEYS: &[&str] = &["ready", "review", "done"];
const ALLOWED_ASK_FIELD_KEYS: &[&str] = &["for", "kind", "park_until", "expires"];

pub(crate) fn validate_claimable_protocol(
    type_name: &str,
    tspec: &TypeSpec,
) -> Result<(), FesError> {
    let Some(claimable) = tspec
        .protocols
        .get("claimable")
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return Ok(());
    };
    validate_claimable_write_through_config(type_name, claimable)?;
    validate_claimable_exclusions(type_name, claimable)?;
    validate_claimable_ask_slots(type_name, claimable)?;
    validate_claimable_board_gates(type_name, claimable)?;
    Ok(())
}

fn validate_optional_bool(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
    key: &str,
) -> Result<(), FesError> {
    let Some(val) = claimable.get(serde_yaml::Value::String(key.to_owned())) else {
        return Ok(());
    };
    if val.as_bool().is_none() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' protocols.claimable.{key} must be a boolean"),
        ));
    }
    Ok(())
}

fn validate_optional_non_empty_str(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
    key: &str,
) -> Result<(), FesError> {
    let Some(val) = claimable.get(serde_yaml::Value::String(key.to_owned())) else {
        return Ok(());
    };
    if val.as_str().is_none_or(|s| s.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' protocols.claimable.{key} must be a non-empty string"),
        ));
    }
    Ok(())
}

fn validate_claimable_write_through_config(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
) -> Result<(), FesError> {
    validate_optional_bool(type_name, claimable, "write_through")?;
    validate_optional_bool(type_name, claimable, "allow_reclaim_in_progress")?;
    validate_optional_non_empty_str(type_name, claimable, "claimed_state")?;
    validate_optional_non_empty_str(type_name, claimable, "release_state")?;
    validate_non_empty_string_list(type_name, claimable, "claimable_states")?;
    if let Some(ttl_val) = claimable.get(serde_yaml::Value::String("default_ttl_secs".to_owned())) {
        let ttl = ttl_val.as_u64().ok_or_else(|| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.default_ttl_secs must be a positive integer"
                ),
            )
        })?;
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

fn validate_non_empty_string_list(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
    key: &str,
) -> Result<(), FesError> {
    let Some(val) = claimable.get(serde_yaml::Value::String(key.to_owned())) else {
        return Ok(());
    };
    let Some(seq) = val.as_sequence() else {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' protocols.claimable.{key} must be a list of strings"),
        ));
    };
    for item in seq {
        if item.as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.{key} entries must be non-empty strings"
                ),
            ));
        }
    }
    Ok(())
}

fn is_valid_exclude_scalar(v: &serde_yaml::Value) -> bool {
    match v {
        serde_yaml::Value::String(s) => !s.trim().is_empty(),
        serde_yaml::Value::Bool(_) | serde_yaml::Value::Number(_) => true,
        serde_yaml::Value::Null
        | serde_yaml::Value::Sequence(_)
        | serde_yaml::Value::Mapping(_)
        | serde_yaml::Value::Tagged(_) => false,
    }
}

fn validate_claimable_exclusions(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
) -> Result<(), FesError> {
    validate_non_empty_string_list(type_name, claimable, "exclude_id_prefixes")?;
    validate_non_empty_string_list(type_name, claimable, "exclude_types")?;
    validate_non_empty_string_list(type_name, claimable, "exclude_assignees")?;
    validate_non_empty_string_list(type_name, claimable, "exclude_if_present")?;
    validate_optional_bool(type_name, claimable, "exclude_blocked")?;
    let Some(ef_val) = claimable.get(serde_yaml::Value::String("exclude_fields".to_owned())) else {
        return Ok(());
    };
    let Some(ef_map) = ef_val.as_mapping() else {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' protocols.claimable.exclude_fields must be a mapping of field name to scalar or list of scalars"
            ),
        ));
    };
    for (k, v) in ef_map {
        let field = k
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' protocols.claimable.exclude_fields keys must be non-empty strings"
                    ),
                )
            })?;
        match v {
            serde_yaml::Value::Sequence(seq) => {
                if seq.is_empty() || !seq.iter().all(is_valid_exclude_scalar) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!(
                            "type '{type_name}' protocols.claimable.exclude_fields.{field} must be a non-empty list of scalars (string, bool, or number)"
                        ),
                    ));
                }
            }
            serde_yaml::Value::String(_)
            | serde_yaml::Value::Bool(_)
            | serde_yaml::Value::Number(_) => {
                if !is_valid_exclude_scalar(v) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!(
                            "type '{type_name}' protocols.claimable.exclude_fields.{field} must be a non-empty scalar (string, bool, or number)"
                        ),
                    ));
                }
            }
            serde_yaml::Value::Null
            | serde_yaml::Value::Mapping(_)
            | serde_yaml::Value::Tagged(_) => {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' protocols.claimable.exclude_fields.{field} must be a scalar or list of scalars"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn validate_claimable_ask_slots(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
) -> Result<(), FesError> {
    for key in ["ask_for", "ask_kind", "park_until"] {
        validate_optional_non_empty_str(type_name, claimable, key)?;
    }
    let Some(af_val) = claimable.get(serde_yaml::Value::String("ask_fields".to_owned())) else {
        return Ok(());
    };
    let Some(af_map) = af_val.as_mapping() else {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' protocols.claimable.ask_fields must be a mapping (allowed keys: {})",
                ALLOWED_ASK_FIELD_KEYS.join(", ")
            ),
        ));
    };
    for (k, v) in af_map {
        let key_str = k.as_str().ok_or_else(|| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.ask_fields keys must be strings (allowed keys: {})",
                    ALLOWED_ASK_FIELD_KEYS.join(", ")
                ),
            )
        })?;
        if !ALLOWED_ASK_FIELD_KEYS.contains(&key_str) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.ask_fields contains unknown key '{key_str}'; allowed keys: {}",
                    ALLOWED_ASK_FIELD_KEYS.join(", ")
                ),
            )
            .with_did_you_mean(
                ALLOWED_ASK_FIELD_KEYS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ));
        }
        if v.as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.ask_fields.{key_str} must be a non-empty string"
                ),
            ));
        }
    }
    Ok(())
}

fn validate_claimable_board_gates(
    type_name: &str,
    claimable: &serde_yaml::Mapping,
) -> Result<(), FesError> {
    let Some(board) = claimable
        .get(serde_yaml::Value::String("board".to_owned()))
        .and_then(serde_yaml::Value::as_mapping)
    else {
        return Ok(());
    };
    let Some(gates_val) = board.get(serde_yaml::Value::String("gates".to_owned())) else {
        return Ok(());
    };
    let Some(gates_map) = gates_val.as_mapping() else {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' protocols.claimable.board.gates must be a mapping (allowed keys: {})",
                ALLOWED_BOARD_GATE_KEYS.join(", ")
            ),
        ));
    };
    for (k, v) in gates_map {
        let key_str = k.as_str().ok_or_else(|| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.board.gates keys must be strings (allowed keys: {})",
                    ALLOWED_BOARD_GATE_KEYS.join(", ")
                ),
            )
        })?;
        if !ALLOWED_BOARD_GATE_KEYS.contains(&key_str) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.board.gates contains unknown key '{key_str}'; allowed keys: {}",
                    ALLOWED_BOARD_GATE_KEYS.join(", ")
                ),
            )
            .with_did_you_mean(
                ALLOWED_BOARD_GATE_KEYS
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect(),
            ));
        }
        let Some(seq) = v.as_sequence() else {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' protocols.claimable.board.gates.{key_str} must be a list of gate predicates"
                ),
            ));
        };
        for item in seq {
            if item.as_str().is_none_or(|s| s.trim().is_empty()) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' protocols.claimable.board.gates.{key_str} entries must be non-empty strings"
                    ),
                ));
            }
        }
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
"#;
        assert!(KbSchema::parse_yaml(valid).is_ok());

        for (bad_fragment, expected_msg) in [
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
