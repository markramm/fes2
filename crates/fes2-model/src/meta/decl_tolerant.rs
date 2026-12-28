//! Reads `meta_fields` declarations from `kb.yaml` without failing on a bad one.
//!
//! A declaration that breaks the rules is reported and ignored on reads and writes, so one bad
//! line does not make every entry in the KB unreadable. The strict `KbSchema::parse_yaml` still
//! rejects it during `init` and `migrate`.

use crate::error::{ErrorCode, FesError};
use crate::meta::decl::{parse_and_validate_meta_field_decl, MetaFieldDecl, MetaFieldsConfig};
use crate::schema::{parse_cold_copy_strip_sections_yaml, KbSchema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A single `meta_fields` declaration in `kb.yaml` that was refused and ignored on read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RefusedMetaDecl {
    /// Scope string matching ADR-0055 conformance protocol: `"kb"` or `"types.<name>"`.
    pub scope: String,
    /// Raw declaration text from `kb.yaml`.
    pub declaration: String,
    /// Human-readable reason the declaration was refused.
    pub reason: String,
}

/// Tolerantly parses a `meta_fields` list, keeping valid declarations and collecting refused ones.
pub fn parse_meta_field_list_tolerant(
    scope: &str,
    raw_list: &[String],
) -> (Vec<MetaFieldDecl>, Vec<RefusedMetaDecl>) {
    let mut accepted = Vec::with_capacity(raw_list.len());
    let mut refused = Vec::new();
    let mut seen = BTreeSet::new();
    let mut whole_roots = BTreeSet::new();
    let mut subkey_roots = BTreeSet::new();

    for raw in raw_list {
        match parse_and_validate_meta_field_decl(scope, raw) {
            Ok(decl) => {
                let overlaps = match &decl {
                    MetaFieldDecl::Whole(f) => subkey_roots.contains(f),
                    MetaFieldDecl::SubKey { field, .. }
                    | MetaFieldDecl::ListItemSubKey { field, .. } => whole_roots.contains(field),
                };
                if overlaps {
                    let root = decl.root_field();
                    refused.push(RefusedMetaDecl {
                        scope: scope.to_owned(),
                        declaration: raw.clone(),
                        reason: format!(
                            "{scope}: meta_fields declares overlapping whole field '{root}' and sub-key split on '{root}'"
                        ),
                    });
                    continue;
                }
                match &decl {
                    MetaFieldDecl::Whole(f) => {
                        whole_roots.insert(f.clone());
                    }
                    MetaFieldDecl::SubKey { field, .. }
                    | MetaFieldDecl::ListItemSubKey { field, .. } => {
                        subkey_roots.insert(field.clone());
                    }
                }
                if seen.insert(decl.clone()) {
                    accepted.push(decl);
                }
            }
            Err(err) => refused.push(RefusedMetaDecl {
                scope: scope.to_owned(),
                declaration: raw.clone(),
                reason: err.message,
            }),
        }
    }
    (accepted, refused)
}

pub(crate) fn collect_refused_meta_fields_for_config(
    scope: &str,
    cfg: Option<&MetaFieldsConfig>,
    out: &mut Vec<RefusedMetaDecl>,
) {
    match cfg {
        None | Some(MetaFieldsConfig::Defaults) => {}
        Some(MetaFieldsConfig::Explicit(list)) => {
            let (_, refused) = parse_meta_field_list_tolerant(scope, list);
            out.extend(refused);
        }
        Some(MetaFieldsConfig::Invalid { raw, reason }) => {
            out.push(RefusedMetaDecl {
                scope: scope.to_owned(),
                declaration: raw.clone(),
                reason: reason.clone(),
            });
        }
    }
}

pub(crate) fn collect_all_refused_meta_fields(schema: &KbSchema) -> Vec<RefusedMetaDecl> {
    let mut refused = Vec::new();
    collect_refused_meta_fields_for_config("kb", schema.meta_fields.as_ref(), &mut refused);
    for (type_name, tspec) in &schema.types {
        let scope = format!("types.{type_name}");
        collect_refused_meta_fields_for_config(&scope, tspec.meta_fields.as_ref(), &mut refused);
    }
    refused
}

impl KbSchema {
    /// Parses `kb.yaml` for serving/reading: refused `meta_fields` declarations are recorded in
    /// `schema.refused_meta_fields` and ignored instead of refusing every read in the KB.
    pub fn parse_yaml_for_read(raw: &str) -> Result<Self, FesError> {
        crate::version::check_raw_kb_yaml_version(raw)?;
        let mut schema: Self = crate::yaml::from_str(raw).map_err(|err| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!("failed to parse kb.yaml: {err}"),
            )
        })?;
        schema.unknown_field_types =
            crate::schema::compat::collect_unknown_field_types(&schema.types);
        let _ = parse_cold_copy_strip_sections_yaml(raw)?;
        schema.validate_self_inner(false)?;
        schema.refused_meta_fields = collect_all_refused_meta_fields(&schema);
        Ok(schema)
    }
}
