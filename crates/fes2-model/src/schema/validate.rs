//! `KbSchema::validate_self`: the checks a parsed `kb.yaml` must pass, covering types, fields,
//! relation inverses, path templates, state requirements and dedupe rules.

use crate::error::{ErrorCode, FesError};
use crate::schema::{
    FieldItemSpec, FieldSpec, FieldType, KbSchema, RelationTopology, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};

impl KbSchema {
    pub fn validate_self(&self) -> Result<(), FesError> {
        self.validate_self_inner(true)
    }

    pub(crate) fn validate_self_inner(&self, strict_meta_fields: bool) -> Result<(), FesError> {
        crate::version::validate_kb_schema_version(self.version)?;
        if !self.name.is_empty() || !self.is_format1() {
            crate::validate_safe_name("kb.yaml 'name'", &self.name)?;
        }
        self.validate_strictness_flags()?;
        self.validate_unknown_field_types()?;
        if strict_meta_fields {
            crate::meta::decl::validate_meta_fields_config("kb.yaml", self.meta_fields.as_ref())?;
        }
        self.validate_type_aliases()?;
        crate::glob::validate_ignore_globs(&self.ignore_globs)?;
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
            self.validate_type_spec(type_name, tspec, strict_meta_fields)?;
        }
        for (prof_name, prof) in &self.orient_profiles {
            crate::schema::validate_orient::validate_orient_profile(prof_name, prof)?;
        }
        crate::schema::archive::validate_archive_roots(&self.archives)?;
        self.pack()?;
        Ok(())
    }

    fn validate_type_spec(
        &self,
        type_name: &str,
        tspec: &TypeSpec,
        strict_meta_fields: bool,
    ) -> Result<(), FesError> {
        if let Some(def_path) = &tspec.default_path {
            validate_default_path_template(type_name, def_path)?;
        }
        for (field_name, fspec) in &tspec.fields {
            if !self.is_format1()
                && (UNIVERSAL_REQUIRED_FIELDS.contains(&field_name.as_str())
                    || UNIVERSAL_OPTIONAL_FIELDS.contains(&field_name.as_str()))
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
                    validate_state_requirement(type_name, req_state, tspec, req)?;
                }
            }
        }
        if let Some(dedupe) = &tspec.unique_while_open {
            validate_dedupe_spec(type_name, tspec, dedupe)?;
        }
        if strict_meta_fields {
            crate::meta::decl::validate_meta_fields_config(
                &format!("type '{type_name}'"),
                tspec.meta_fields.as_ref(),
            )?;
        }
        crate::schema::validate_claimable::validate_claimable_protocol(type_name, tspec)?;
        Ok(())
    }

    fn validate_field_spec(
        &self,
        type_name: &str,
        field_path: &str,
        fspec: &FieldSpec,
        is_top_level: bool,
    ) -> Result<(), FesError> {
        if self.is_format1() && fspec.unknown_type_name.is_some() {
            return Ok(());
        }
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
            if !matches!(fspec.field_type, FieldType::List) {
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
        if self.is_format1() && item_spec.unknown_type_name.is_some() {
            return Ok(());
        }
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
            if !matches!(item_spec.item_type, FieldType::List) {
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
        if self.is_format1() {
            return Ok(());
        }
        for target_t in target_types {
            let qualified = target_t.split_once(':');
            let is_cross_kb = qualified.is_some_and(|(kb, ty)| !kb.is_empty() && !ty.is_empty());
            if !is_cross_kb && self.resolve_type_name(target_t).is_none() {
                let suggestion = if qualified.is_some() {
                    "Write a type from another KB as `<kb>:<type>` with both parts filled in (for example `\"lore:faction\"`).".to_owned()
                } else {
                    format!(
                        "Declare '{target_t}' under `types` in this kb.yaml, or qualify a type from another KB as `<kb>:{target_t}` (for example `\"lore:{target_t}\"`)."
                    )
                };
                let message = format!(
                    "type '{type_name}' field '{field_path}' references unknown target_type '{target_t}'"
                );
                return Err(
                    FesError::new(ErrorCode::SchemaMismatch, message).with_suggestion(suggestion)
                );
            }
        }
        Ok(())
    }
}

fn validate_default_path_template(type_name: &str, def_path: &str) -> Result<(), FesError> {
    let trimmed = def_path.trim();
    let has_drive_prefix = trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':';
    let invalid = trimmed.is_empty()
        || trimmed != def_path
        || def_path.contains('\0')
        || def_path.contains('\\')
        || def_path.starts_with('/')
        || def_path.ends_with('/')
        || has_drive_prefix
        || std::path::Path::new(def_path).is_absolute()
        || def_path
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..");
    if invalid {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "type '{type_name}' default_path '{def_path}' must be a relative path contained within the KB root"
            ),
        ));
    }
    Ok(())
}

enum ResolvedPathTarget<'a> {
    Declared(&'a FieldSpec),
    Universal,
    OpenObjectLeaf,
}

fn validate_declared_path<'a>(
    tspec: &'a TypeSpec,
    path: &str,
) -> Result<ResolvedPathTarget<'a>, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.split('.').any(|seg| seg.trim().is_empty()) {
        return Err(format!("invalid path '{path}'"));
    }
    let mut parts = trimmed.split('.');
    let root = parts.next().unwrap_or_default().trim();
    if matches!(
        root,
        "id" | "title" | "type" | "summary" | "tags" | "aliases"
    ) {
        return if parts.next().is_some() {
            Err(format!(
                "cannot descend into universal field '{root}' in '{path}'"
            ))
        } else {
            Ok(ResolvedPathTarget::Universal)
        };
    }
    let mut cur = tspec
        .fields
        .get(root)
        .ok_or_else(|| format!("undeclared field '{root}' in path '{path}'"))?;
    for seg in parts {
        let prop = seg.trim();
        if !matches!(cur.field_type, FieldType::Object) {
            return Err(format!(
                "path '{path}' descends through non-object segment '{prop}'"
            ));
        }
        if cur.properties.is_empty() {
            return Ok(ResolvedPathTarget::OpenObjectLeaf);
        }
        cur = cur
            .properties
            .get(prop)
            .ok_or_else(|| format!("undeclared nested property '{prop}' in path '{path}'"))?;
    }
    Ok(ResolvedPathTarget::Declared(cur))
}

fn validate_state_requirement(
    type_name: &str,
    req_state: &str,
    tspec: &TypeSpec,
    req: &crate::StateRequirementSpec,
) -> Result<(), FesError> {
    let target = validate_declared_path(tspec, &req.path).map_err(|msg| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' state_requirements[{req_state}] {msg}"),
        )
    })?;
    if req.any_item_matches.is_empty() {
        return Ok(());
    }
    match target {
        ResolvedPathTarget::OpenObjectLeaf => Ok(()),
        ResolvedPathTarget::Universal => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' state_requirements[{req_state}] any_item_matches cannot target universal field '{}'", req.path),
        )),
        ResolvedPathTarget::Declared(fspec) => {
            if matches!(fspec.field_type, FieldType::Object) && fspec.properties.is_empty() {
                return Ok(());
            }
            if !matches!(fspec.field_type, FieldType::List) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("type '{type_name}' state_requirements[{req_state}] any_item_matches requires list field at '{}'", req.path),
                ));
            }
            if let Some(items) = &fspec.items {
                if !matches!(items.item_type, FieldType::Object) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("type '{type_name}' state_requirements[{req_state}] any_item_matches requires object list items at '{}'", req.path),
                    ));
                }
                if !items.properties.is_empty() {
                    for k in req.any_item_matches.keys() {
                        if !items.properties.contains_key(k) {
                            return Err(FesError::new(
                                ErrorCode::SchemaMismatch,
                                format!("type '{type_name}' state_requirements[{req_state}] any_item_matches references undeclared key '{k}' on '{}'", req.path),
                            ));
                        }
                    }
                }
            }
            Ok(())
        }
    }
}

fn validate_dedupe_spec(
    type_name: &str,
    tspec: &TypeSpec,
    dedupe: &crate::DedupeSpec,
) -> Result<(), FesError> {
    validate_declared_path(tspec, &dedupe.path).map_err(|msg| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("type '{type_name}' unique_while_open {msg}"),
        )
    })?;
    let valid_states: Option<&[String]> = tspec
        .state_machine
        .as_ref()
        .map(|sm| sm.states.as_slice())
        .or_else(|| {
            tspec
                .fields
                .get("status")
                .filter(|f| matches!(f.field_type, FieldType::Select))
                .map(|f| f.options.as_slice())
        });
    if let Some(states) = valid_states {
        for st in &dedupe.settled_states {
            if !states.iter().any(|s| s == st) {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{type_name}' unique_while_open.settled_states references undeclared state '{st}'"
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
        assert!(err.message.contains("verdicts[].reviewer") && err.message.contains("ghost_type"));

        let bad_nested_ref_list = BASE_NESTED_SCHEMA.replace(
            "evidence: { type: ref_list, target_types: [person, \"sources:doc\"] }",
            "evidence: { type: ref_list, target_types: [phantom_type] }",
        );
        let err = KbSchema::parse_yaml(&bad_nested_ref_list).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(
            err.message.contains("verdicts[].evidence") && err.message.contains("phantom_type")
        );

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

        for (from, to, needle) in [
            ("- path: verdicts", "- path: \"claim.\"", "invalid path"),
            (
                "- path: verdicts",
                "- path: ghost_field",
                "undeclared field",
            ),
            ("path: schedule.dedupe", "path: \" . \"", "invalid path"),
            (
                "path: schedule.dedupe",
                "path: schedule.bogus",
                "undeclared nested property",
            ),
            (
                "settled_states: [done]",
                "settled_states: [archived]",
                "undeclared state",
            ),
            (
                "any_item_matches: { pass: fact_check, verdict: holds }",
                "any_item_matches: { bogus_key: true }",
                "undeclared key",
            ),
        ] {
            let err = KbSchema::parse_yaml(&BASE_NESTED_SCHEMA.replace(from, to)).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch);
            assert!(
                err.message.contains(needle),
                "expected '{needle}' in {}",
                err.message
            );
        }

        for bad in [
            BASE_NESTED_SCHEMA.replace("settled_states: [done]", "unknown_key: true"),
            BASE_NESTED_SCHEMA.replace("any_item_matches: { pass: fact_check, verdict: holds }", "any_item_matches: {}"),
            "version: 2\nname: bad\ntypes:\n  note:\n    fields:\n      r: { type: ref_list, items: { type: text } }\n".to_owned(),
            "version: 2\nname: bad\ntypes:\n  note:\n    unique_while_open: { path: status, settled_states: [bogus] }\n    fields:\n      status: { type: select, options: [open, done] }\n".to_owned(),
        ] {
            assert_eq!(KbSchema::parse_yaml(&bad).unwrap_err().code, ErrorCode::SchemaMismatch);
        }
        let items_err = KbSchema::parse_yaml("version: 2\nname: bad\ntypes:\n  note:\n    fields:\n      title_note: { type: text, items: { type: text } }\n").unwrap_err();
        assert_eq!(items_err.code, ErrorCode::SchemaMismatch);
        assert!(items_err.message.contains("only valid on list fields"));
        let props_err = KbSchema::parse_yaml("version: 2\nname: bad\ntypes:\n  note:\n    fields:\n      rows: { type: list, items: { type: text, properties: { a: { type: text } } } }\n").unwrap_err();
        assert_eq!(props_err.code, ErrorCode::SchemaMismatch);
        assert!(props_err.message.contains("only valid on type: object"));

        for bad_path in [
            "../escape/{id}.md",
            "notes/../../{id}.md",
            "/etc/{id}.md",
            "C:/escape/{id}.md",
            "notes\\\\..\\\\{id}.md",
            "notes/./{id}.md",
            "",
        ] {
            let yaml = format!(
                "version: 2\nname: bad\ntypes:\n  note:\n    default_path: \"{bad_path}\"\n    fields: {{}}\n"
            );
            let err = KbSchema::parse_yaml(&yaml).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "path={bad_path}");
            assert!(err.message.contains("default_path"), "{}", err.message);
        }
    }
}
