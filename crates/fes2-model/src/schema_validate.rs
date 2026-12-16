use crate::error::{ErrorCode, FesError};
use crate::schema::{
    FieldItemSpec, FieldSpec, FieldType, KbSchema, RelationTopology, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};

impl KbSchema {
    pub fn validate_self(&self) -> Result<(), FesError> {
        if self.version != 2 {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "unsupported kb.yaml version {}; expected version: 2",
                    self.version
                ),
            )
            .with_suggestion("Run 'fes2 migrate' or set 'version: 2' in kb.yaml."));
        }
        if self.name.trim().is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                "kb.yaml 'name' must not be empty",
            ));
        }
        for (rel_name, rel) in &self.relations {
            if rel.topology == Some(RelationTopology::Tree) && rel.parent.is_none() {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "relation '{rel_name}' declares topology: tree without required 'parent: dst | src'"
                    ),
                ));
            }
            if rel.parent.is_some() && rel.topology != Some(RelationTopology::Tree) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "relation '{rel_name}' declares 'parent' which is only valid with topology: tree"
                    ),
                ));
            }
        }
        for (type_name, tspec) in &self.types {
            self.validate_type_spec(type_name, tspec)?;
        }
        Ok(())
    }

    fn validate_type_spec(&self, type_name: &str, tspec: &TypeSpec) -> Result<(), FesError> {
        for (field_name, fspec) in &tspec.fields {
            if UNIVERSAL_REQUIRED_FIELDS.contains(&field_name.as_str())
                || UNIVERSAL_OPTIONAL_FIELDS.contains(&field_name.as_str())
            {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("type '{type_name}' redeclares universal base field '{field_name}'"),
                ));
            }
            self.validate_field_spec(type_name, field_name, fspec, true)?;
        }
        if let Some(sm) = &tspec.state_machine {
            if !tspec.fields.contains_key(&sm.field) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' state_machine references undeclared field '{}'",
                        sm.field
                    ),
                ));
            }
            for (req_state, reqs) in &sm.state_requirements {
                if !sm.states.iter().any(|s| s == req_state) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!(
                            "type '{type_name}' state_requirements references undeclared state '{req_state}'"
                        ),
                    ));
                }
                for req in reqs {
                    if !is_valid_dotted_path(&req.path) {
                        return Err(FesError::new(
                            ErrorCode::SchemaMismatch,
                            format!(
                                "type '{type_name}' state_requirements[{req_state}] has invalid path '{}'",
                                req.path
                            ),
                        ));
                    }
                }
            }
        }
        if let Some(dedupe) = &tspec.unique_while_open {
            if !is_valid_dotted_path(&dedupe.path) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' unique_while_open has invalid path '{}'",
                        dedupe.path
                    ),
                ));
            }
            if let Some(sm) = &tspec.state_machine {
                for st in &dedupe.settled_states {
                    if !sm.states.iter().any(|s| s == st) {
                        return Err(FesError::new(
                            ErrorCode::SchemaMismatch,
                            format!(
                                "type '{type_name}' unique_while_open.settled_states references undeclared state '{st}'"
                            ),
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn validate_field_spec(
        &self,
        type_name: &str,
        field_path: &str,
        fspec: &FieldSpec,
        is_top_level: bool,
    ) -> Result<(), FesError> {
        if matches!(fspec.field_type, FieldType::Select) && fspec.options.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("type '{type_name}' select field '{field_path}' has empty options"),
            ));
        }
        if !fspec.properties.is_empty() && !matches!(fspec.field_type, FieldType::Object) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' field '{field_path}' declares 'properties' which is only valid on type: object"
                ),
            ));
        }
        for (prop_name, prop_spec) in &fspec.properties {
            self.validate_field_spec(
                type_name,
                &format!("{field_path}.{prop_name}"),
                prop_spec,
                false,
            )?;
        }
        if let Some(item_spec) = &fspec.items {
            if !matches!(fspec.field_type, FieldType::List | FieldType::RefList) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' field '{field_path}' declares 'items' which is only valid on list fields"
                    ),
                ));
            }
            self.validate_item_spec(type_name, field_path, item_spec)?;
        }
        if matches!(fspec.field_type, FieldType::Ref | FieldType::RefList) {
            self.validate_target_types(type_name, field_path, &fspec.target_types)?;
            if is_top_level {
                self.validate_top_level_inverse(type_name, field_path, fspec)?;
            }
        }
        Ok(())
    }

    fn validate_top_level_inverse(
        &self,
        type_name: &str,
        field_path: &str,
        fspec: &FieldSpec,
    ) -> Result<(), FesError> {
        let Some(inv) = &fspec.inverse else {
            return Ok(());
        };
        match self.relations.get(field_path) {
            None => Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' ref field '{field_path}' declares inverse '{inv}' but '{field_path}' is missing from top-level relations"
                ),
            )),
            Some(rel) if &rel.inverse != inv => Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' ref field '{field_path}' inverse '{inv}' mismatches top-level relations inverse '{}'",
                    rel.inverse
                ),
            )),
            Some(_) => Ok(()),
        }
    }

    fn validate_item_spec(
        &self,
        type_name: &str,
        field_path: &str,
        item_spec: &FieldItemSpec,
    ) -> Result<(), FesError> {
        let item_path = format!("{field_path}[]");
        if matches!(item_spec.item_type, FieldType::Select) && item_spec.options.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("type '{type_name}' select item '{item_path}' has empty options"),
            ));
        }
        if !item_spec.properties.is_empty() && !matches!(item_spec.item_type, FieldType::Object) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "type '{type_name}' item '{item_path}' declares 'properties' which is only valid on type: object"
                ),
            ));
        }
        for (prop_name, prop_spec) in &item_spec.properties {
            self.validate_field_spec(
                type_name,
                &format!("{item_path}.{prop_name}"),
                prop_spec,
                false,
            )?;
        }
        if let Some(inner) = &item_spec.items {
            if !matches!(item_spec.item_type, FieldType::List | FieldType::RefList) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' item '{item_path}' declares nested 'items' on non-list type"
                    ),
                ));
            }
            self.validate_item_spec(type_name, &item_path, inner)?;
        }
        if matches!(item_spec.item_type, FieldType::Ref | FieldType::RefList) {
            self.validate_target_types(type_name, &item_path, &item_spec.target_types)?;
        }
        Ok(())
    }

    fn validate_target_types(
        &self,
        type_name: &str,
        field_path: &str,
        target_types: &[String],
    ) -> Result<(), FesError> {
        for target_t in target_types {
            let is_cross_kb = target_t
                .split_once(':')
                .is_some_and(|(kb, ty)| !kb.is_empty() && !ty.is_empty());
            if !is_cross_kb && !self.types.contains_key(target_t) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' field '{field_path}' references unknown target_type '{target_t}'"
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn is_valid_dotted_path(path: &str) -> bool {
    let trimmed = path.trim();
    !trimmed.is_empty() && trimmed.split('.').all(|seg| !seg.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use crate::{ErrorCode, KbSchema};

    const BASE_NESTED_SCHEMA: &str = r#"version: 2
name: editorial
types:
  person:
    fields:
      role: { type: text }
  pitch:
    unique_while_open:
      path: schedule.dedupe
      settled_states: [done]
    state_machine:
      field: status
      initial: draft
      settled: [done]
      states: [draft, ready, done]
      state_requirements:
        ready:
          - path: verdicts
            any_item_matches: { pass: fact_check, verdict: holds }
    fields:
      status: { type: select, options: [draft, ready, done], default: draft, required: true }
      extra_meta: { type: object }
      schedule:
        type: object
        properties:
          due_date: { type: date, required: true }
          dedupe: { type: text }
      verdicts:
        type: list
        items:
          type: object
          properties:
            pass: { type: text, required: true }
            verdict: { type: select, options: [holds, fails], required: true }
            reviewer: { type: ref, target_types: [person] }
            evidence: { type: ref_list, target_types: [person, "sources:doc"] }
"#;

    #[test]
    fn nested_list_of_object_validates_select_options_and_ref_target_types() {
        assert!(KbSchema::parse_yaml(BASE_NESTED_SCHEMA).is_ok());

        let empty_nested_select = BASE_NESTED_SCHEMA.replace(
            "verdict: { type: select, options: [holds, fails], required: true }",
            "verdict: { type: select, options: [], required: true }",
        );
        let err = KbSchema::parse_yaml(&empty_nested_select).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("verdicts[].verdict"),
            "{}",
            err.message
        );
        assert!(err.message.contains("empty options"), "{}", err.message);

        let bad_nested_ref = BASE_NESTED_SCHEMA.replace(
            "reviewer: { type: ref, target_types: [person] }",
            "reviewer: { type: ref, target_types: [ghost_type] }",
        );
        let err = KbSchema::parse_yaml(&bad_nested_ref).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("verdicts[].reviewer"),
            "{}",
            err.message
        );
        assert!(err.message.contains("ghost_type"), "{}", err.message);

        let bad_nested_ref_list = BASE_NESTED_SCHEMA.replace(
            "evidence: { type: ref_list, target_types: [person, \"sources:doc\"] }",
            "evidence: { type: ref_list, target_types: [phantom_type] }",
        );
        let err = KbSchema::parse_yaml(&bad_nested_ref_list).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("verdicts[].evidence"),
            "{}",
            err.message
        );
        assert!(err.message.contains("phantom_type"), "{}", err.message);

        let bad_list_item_select = concat!(
            "version: 2\nname: bad\ntypes:\n  note:\n    fields:\n",
            "      tags_sel: { type: list, items: { type: select, options: [] } }\n",
        );
        let err = KbSchema::parse_yaml(bad_list_item_select).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("tags_sel[]"), "{}", err.message);
    }

    #[test]
    fn rejects_invalid_state_requirements_dedupe_paths_and_misplaced_item_shapes() {
        let bad_req_state = BASE_NESTED_SCHEMA.replace("ready:\n", "unknown_state:\n");
        let err = KbSchema::parse_yaml(&bad_req_state).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("undeclared state"), "{}", err.message);

        let bad_req_path = BASE_NESTED_SCHEMA.replace("- path: verdicts", "- path: \"claim.\"");
        let err = KbSchema::parse_yaml(&bad_req_path).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("invalid path"), "{}", err.message);

        let bad_dedupe_path = BASE_NESTED_SCHEMA.replace("path: schedule.dedupe", "path: \" . \"");
        let err = KbSchema::parse_yaml(&bad_dedupe_path).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("invalid path"), "{}", err.message);

        let bad_dedupe_settled =
            BASE_NESTED_SCHEMA.replace("settled_states: [done]", "settled_states: [archived]");
        let err = KbSchema::parse_yaml(&bad_dedupe_settled).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("undeclared state"), "{}", err.message);

        let items_on_scalar = concat!(
            "version: 2\nname: bad\ntypes:\n  note:\n    fields:\n",
            "      title_note: { type: text, items: { type: text } }\n",
        );
        let err = KbSchema::parse_yaml(items_on_scalar).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("only valid on list fields"),
            "{}",
            err.message
        );

        let props_on_scalar_item = concat!(
            "version: 2\nname: bad\ntypes:\n  note:\n    fields:\n",
            "      rows: { type: list, items: { type: text, properties: { a: { type: text } } } }\n",
        );
        let err = KbSchema::parse_yaml(props_on_scalar_item).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("only valid on type: object"),
            "{}",
            err.message
        );
    }
}
