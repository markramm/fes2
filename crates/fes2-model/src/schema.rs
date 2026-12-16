use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const UNIVERSAL_REQUIRED_FIELDS: &[&str] = &["id", "title", "type"];
pub const UNIVERSAL_OPTIONAL_FIELDS: &[&str] = &["summary", "tags", "aliases"];

/// Truth-functional polarity of a directed relation between entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicRole {
    /// Target entry corroborates or provides evidence for source (or vice-versa).
    Supports,
    /// Source entry challenges, refutes, or contradicts target entry.
    Contradicts,
    /// Source entry's validity rests on target entry as a premise (`source depends_on target`).
    DependsOn,
    /// Source entry replaces an older/obsolete target entry.
    Supersedes,
}

/// Graph topology invariant for a declared relation (ADR-0007 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationTopology {
    /// Strict rooted tree/forest with declared `parent` polarity (`dst` or `src`) and zero cycles.
    Tree,
    /// Directed acyclic graph (multi-parent diamonds allowed, zero cycles).
    Dag,
    /// General directed network (cycles allowed).
    Network,
    /// Symmetric relation (cycles allowed; `inverse == relation_name` default).
    Symmetric,
}

impl RelationTopology {
    /// Returns lowercase wire/SQL identifier for this topology.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Dag => "dag",
            Self::Network => "network",
            Self::Symmetric => "symmetric",
        }
    }
}

/// Parent direction for `topology: tree` relations (`ADR-0007` §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeParent {
    /// Child points to parent (`src -> dst`, e.g. `subtask_of`, `parent_org`): `out-degree <= 1`.
    Dst,
    /// Parent points to children (`src -> dst`, e.g. `subsidiaries`): `in-degree <= 1`.
    Src,
}

impl TreeParent {
    /// Returns lowercase wire/SQL identifier for tree parent direction.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dst => "dst",
            Self::Src => "src",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationSpec {
    pub inverse: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epistemic_role: Option<EpistemicRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<RelationTopology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TreeParent>,
}

impl RelationSpec {
    /// Resolves explicit `epistemic_role` or infers standard truth-functional conventions.
    pub fn effective_epistemic_role(&self, relation_name: &str) -> Option<EpistemicRole> {
        if let Some(explicit) = self.epistemic_role {
            return Some(explicit);
        }
        match relation_name {
            "supports" | "corroborates" | "evidences" => Some(EpistemicRole::Supports),
            "contradicts" | "refutes" | "challenges" => Some(EpistemicRole::Contradicts),
            "depends_on" | "rests_on" | "premises" => Some(EpistemicRole::DependsOn),
            "supersedes" => Some(EpistemicRole::Supersedes),
            _ => None,
        }
    }

    /// Resolves explicit `topology` or ADR-0007 §3 default (`symmetric` if `inverse == name`, else `network`).
    pub fn effective_topology(&self, relation_name: &str) -> RelationTopology {
        if let Some(explicit) = self.topology {
            return explicit;
        }
        if self.inverse == relation_name {
            RelationTopology::Symmetric
        } else {
            RelationTopology::Network
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    Number,
    Boolean,
    Date,
    Timestamp,
    Select,
    Sequence,
    List,
    Object,
    Ref,
    RefList,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldItemSpec {
    #[serde(rename = "type")]
    pub item_type: FieldType,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSpec {
    #[serde(rename = "type")]
    pub field_type: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<FieldItemSpec>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransitionRule {
    pub from: String,
    pub to: Vec<String>,
    #[serde(default)]
    pub reason_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateMachineSpec {
    pub field: String,
    pub initial: String,
    #[serde(default)]
    pub settled: Vec<String>,
    pub states: Vec<String>,
    #[serde(default)]
    pub transitions: Vec<TransitionRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub enforce_path: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub protocols: BTreeMap<String, serde_yaml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_machine: Option<StateMachineSpec>,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrientSectionSpec {
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_words: Option<usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta_tail: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrientProfileSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub budget_words: usize,
    #[serde(default)]
    pub sections: Vec<OrientSectionSpec>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpistemicPolicySpec {
    #[serde(default)]
    pub require_primary_tier: bool,
    #[serde(default)]
    pub allow_kb_self_citation: bool,
}

/// Declarative `kb.yaml` v2 schema (ADR-0002).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KbSchema {
    pub version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub epistemic: EpistemicPolicySpec,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relations: BTreeMap<String, RelationSpec>,
    #[serde(default)]
    pub types: BTreeMap<String, TypeSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub orient_profiles: BTreeMap<String, OrientProfileSpec>,
}

impl KbSchema {
    pub fn parse_yaml(raw: &str) -> Result<Self, FesError> {
        let schema: Self = serde_yaml::from_str(raw).map_err(|err| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!("failed to parse kb.yaml: {err}"),
            )
        })?;
        schema.validate_self()?;
        Ok(schema)
    }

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
            if matches!(fspec.field_type, FieldType::Select) && fspec.options.is_empty() {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!("type '{type_name}' select field '{field_name}' has empty options"),
                ));
            }
            if matches!(fspec.field_type, FieldType::Ref | FieldType::RefList) {
                for target_t in &fspec.target_types {
                    let is_cross_kb = target_t
                        .split_once(':')
                        .is_some_and(|(kb, ty)| !kb.is_empty() && !ty.is_empty());
                    if !is_cross_kb && !self.types.contains_key(target_t) {
                        return Err(FesError::new(
                            ErrorCode::SchemaMismatch,
                            format!(
                                "type '{type_name}' field '{field_name}' references unknown target_type '{target_t}'"
                            ),
                        ));
                    }
                }
                if let Some(inv) = &fspec.inverse {
                    match self.relations.get(field_name) {
                        None => {
                            return Err(FesError::new(
                                ErrorCode::SchemaMismatch,
                                format!(
                                    "type '{type_name}' ref field '{field_name}' declares inverse '{inv}' but '{field_name}' is missing from top-level relations"
                                ),
                            ));
                        }
                        Some(rel) if &rel.inverse != inv => {
                            return Err(FesError::new(
                                ErrorCode::SchemaMismatch,
                                format!(
                                    "type '{type_name}' ref field '{field_name}' inverse '{inv}' mismatches top-level relations inverse '{}'",
                                    rel.inverse
                                ),
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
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
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::KbSchema;

    #[test]
    fn parses_real_fes2_kb_schema() {
        let raw = include_str!("../../../kb/kb.yaml");
        let schema = KbSchema::parse_yaml(raw).unwrap();
        assert_eq!(schema.version, 2);
        assert_eq!(schema.name, "fes2-kb");
        assert!(schema.types.contains_key("adr"));
        assert!(schema.types.contains_key("backlog_item"));
        assert!(schema.orient_profiles.contains_key("dev"));
        assert!(schema.orient_profiles.contains_key("reviewer"));
    }

    #[test]
    fn allows_cross_kb_target_types_and_rejects_unknown_local_types() {
        let valid_yaml = concat!(
            "version: 2\n",
            "name: research\n",
            "relations:\n",
            "  cites_entity: { inverse: cited_by }\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      cites_entity: { type: ref_list, target_types: [\"entities:person\", note], inverse: cited_by }\n",
        );
        assert!(KbSchema::parse_yaml(valid_yaml).is_ok());

        let invalid_yaml = concat!(
            "version: 2\n",
            "name: research\n",
            "relations:\n",
            "  cites_entity: { inverse: cited_by }\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      cites_entity: { type: ref_list, target_types: [bogus_local_type], inverse: cited_by }\n",
        );
        assert!(KbSchema::parse_yaml(invalid_yaml).is_err());
    }
}
