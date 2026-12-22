use crate::error::{ErrorCode, FesError};
use crate::protocol_bindings::ProtocolBindings;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const UNIVERSAL_REQUIRED_FIELDS: &[&str] = &["id", "title", "type"];
pub const UNIVERSAL_OPTIONAL_FIELDS: &[&str] = &["summary", "tags", "aliases"];
pub const DEFAULT_SETTLED_STATES: &[&str] = &["done", "cancelled", "wont_do", "retired"];
pub const DEFAULT_COLD_COPY_STRIP_SECTIONS: &[&str] =
    &["Work Log", "Revision Log", "Fact-Check Log", "Open Items"];

/// Canonical check for whether a status matches the default settled states when no `state_machine` is declared.
pub fn is_default_settled_status(status: &str) -> bool {
    DEFAULT_SETTLED_STATES
        .iter()
        .any(|s| s.eq_ignore_ascii_case(status))
}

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
        self.epistemic_role
            .or_else(|| crate::schema_compat::default_epistemic_role(relation_name))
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
    Any,
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_kb_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldItemSpec {
    #[serde(rename = "type")]
    pub item_type: FieldType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_types: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, FieldSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<FieldItemSpec>>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
    #[serde(skip)]
    pub unknown_type_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldSpec {
    #[serde(rename = "type")]
    pub field_type: FieldType,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub detail: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<FieldItemSpec>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, FieldSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub target_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inverse: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
    #[serde(skip)]
    pub unknown_type_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TransitionRule {
    pub from: String,
    pub to: Vec<String>,
    #[serde(default)]
    pub reason_required: bool,
}

fn deserialize_non_empty_criteria<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let map = BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    if map.is_empty() {
        return Err(serde::de::Error::custom(
            "any_item_matches cannot be empty when specified",
        ));
    }
    Ok(map)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StateRequirementSpec {
    pub path: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub non_empty: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_non_empty_criteria"
    )]
    pub any_item_matches: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StateMachineSpec {
    pub field: String,
    pub initial: String,
    #[serde(default)]
    pub settled: Vec<String>,
    pub states: Vec<String>,
    #[serde(default)]
    pub transitions: Vec<TransitionRule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state_requirements: BTreeMap<String, Vec<StateRequirementSpec>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DedupeSpec {
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settled_states: Vec<String>,
}

impl DedupeSpec {
    /// Returns explicit `settled_states`, falling back to `state_machine.settled` when omitted.
    pub fn effective_settled_states<'a>(
        &'a self,
        sm: Option<&'a StateMachineSpec>,
    ) -> &'a [String] {
        if !self.settled_states.is_empty() {
            &self.settled_states
        } else if let Some(sm) = sm {
            &sm.settled
        } else {
            &[]
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TypeSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_path: Option<String>,
    #[serde(default)]
    pub enforce_path: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_fields: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_undeclared_fields: Option<bool>,
    #[serde(default, skip_serializing_if = "ProtocolBindings::is_empty")]
    pub protocols: ProtocolBindings,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_machine: Option<StateMachineSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_while_open: Option<DedupeSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_fields: Option<crate::meta_decl::MetaFieldsConfig>,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldSpec>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl TypeSpec {
    /// Returns the declared `state_machine.settled` slice, or empty if no state machine is declared.
    pub fn settled_states(&self) -> &[String] {
        self.state_machine
            .as_ref()
            .map_or(&[], |sm| sm.settled.as_slice())
    }

    /// Canonical settled/terminal state list derived from `state_machine.settled` (falling back to
    /// `DEFAULT_SETTLED_STATES` only when no `state_machine` is declared).
    pub fn effective_settled_states(&self) -> Vec<String> {
        match &self.state_machine {
            Some(sm) => sm.settled.clone(),
            None => DEFAULT_SETTLED_STATES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
        }
    }

    /// Canonical check for whether `status` is settled/terminal for this type.
    pub fn is_status_settled(&self, status: &str) -> bool {
        match &self.state_machine {
            Some(sm) => sm.settled.iter().any(|s| s.eq_ignore_ascii_case(status)),
            None => is_default_settled_status(status),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrientSectionSpec {
    pub name: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, alias = "file", skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_glob: Option<String>,
    #[serde(default, alias = "heading", skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow: Vec<String>,
    #[serde(default, alias = "fields", skip_serializing_if = "Vec::is_empty")]
    pub keep: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap_words: Option<usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta_tail: BTreeMap<String, usize>,
    #[serde(
        default,
        alias = "meta_tail_words",
        skip_serializing_if = "Option::is_none"
    )]
    pub meta_tail_cap_words: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_kinds: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OrientProfileSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub budget_words: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
    #[serde(
        default,
        alias = "meta_tail_words",
        skip_serializing_if = "Option::is_none"
    )]
    pub meta_tail_cap_words: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub priority_kinds: Vec<String>,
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

/// Declarative `kb.yaml` schema (Format 1 and Format 2, ADR-0002 / ADR-0055).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KbSchema {
    #[serde(default = "default_kb_schema_version")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_version: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_format_version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_fields: Option<crate::meta_decl::MetaFieldsConfig>,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_fields: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_undeclared_fields: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignore_globs: Vec<String>,
    #[serde(default)]
    pub epistemic: EpistemicPolicySpec,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub relations: BTreeMap<String, RelationSpec>,
    #[serde(
        default,
        deserialize_with = "crate::schema_compat::deserialize_types_map"
    )]
    pub types: BTreeMap<String, TypeSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub orient_profiles: BTreeMap<String, OrientProfileSpec>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archives: BTreeMap<String, crate::schema_archive::ArchiveRootSpec>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
    #[serde(skip)]
    pub is_schemaless: bool,
    #[serde(skip)]
    pub unknown_field_types: Vec<crate::schema_compat::UnknownFieldType>,
    #[serde(skip)]
    pub refused_meta_fields: Vec<crate::meta_decl_tolerant::RefusedMetaDecl>,
}

impl KbSchema {
    pub fn parse_yaml(raw: &str) -> Result<Self, FesError> {
        crate::version::check_raw_kb_yaml_version(raw)?;
        let mut schema: Self = crate::yaml::from_str(raw).map_err(|err| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                format!("failed to parse kb.yaml: {err}"),
            )
        })?;
        schema.unknown_field_types =
            crate::schema_compat::collect_unknown_field_types(&schema.types);
        let _ = parse_cold_copy_strip_sections_yaml(raw)?;
        let _ = schema.search_config()?;
        schema.validate_self()?;
        Ok(schema)
    }

    /// Returns `true` when `rel_path` (relative to KB root) matches any configured `ignore_globs`.
    pub fn is_ignored_path(&self, rel_path: &str) -> bool {
        crate::glob::is_ignored_by_globs(&self.ignore_globs, rel_path)
    }

    /// Returns `true` when every descendant under directory `rel_dir` matches `ignore_globs`.
    pub fn is_ignored_dir(&self, rel_dir: &str) -> bool {
        crate::glob::is_dir_ignored_by_globs(&self.ignore_globs, rel_dir)
    }
}

/// Parses optional top-level `cold_copy_strip_sections` from a `kb.yaml` document.
/// Returns `Ok(None)` when absent or empty so callers fall back to `DEFAULT_COLD_COPY_STRIP_SECTIONS`.
pub fn parse_cold_copy_strip_sections_yaml(raw: &str) -> Result<Option<Vec<String>>, FesError> {
    #[derive(Deserialize)]
    struct ColdCopyYaml {
        #[serde(default)]
        cold_copy_strip_sections: Option<Vec<String>>,
    }
    let parsed: ColdCopyYaml = crate::yaml::from_str(raw).map_err(|err| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("invalid cold_copy_strip_sections in kb.yaml: {err}"),
        )
    })?;
    let Some(items) = parsed.cold_copy_strip_sections else {
        return Ok(None);
    };
    let mut clean = Vec::with_capacity(items.len());
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                "kb.yaml cold_copy_strip_sections entries must be non-empty strings",
            ));
        }
        clean.push(trimmed.to_owned());
    }
    Ok((!clean.is_empty()).then_some(clean))
}

#[cfg(test)]
mod tests {
    use super::KbSchema;

    #[test]
    fn parses_real_fes2_kb_schema() {
        let schema = KbSchema::parse_yaml(include_str!("../../../kb/kb.yaml")).unwrap();
        assert_eq!((schema.version, schema.name.as_str()), (2, "fes2-kb"));
        assert!(schema.types.contains_key("adr") && schema.types.contains_key("backlog_item"));
        assert!(
            schema.orient_profiles.contains_key("dev")
                && schema.orient_profiles.contains_key("reviewer")
        );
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

    #[test]
    fn parses_and_validates_state_requirements_nested_properties_and_dedupe() {
        let valid_yaml = concat!(
            "version: 2\n",
            "name: editorial\n",
            "types:\n",
            "  review_packet:\n",
            "    unique_while_open:\n",
            "      path: schedule.dedupe_key\n",
            "    state_machine:\n",
            "      field: status\n",
            "      initial: draft\n",
            "      settled: [done, closed]\n",
            "      states: [draft, ready, done, closed]\n",
            "      state_requirements:\n",
            "        ready:\n",
            "          - path: schedule.due_date\n",
            "          - path: verdicts\n",
            "            any_item_matches: { pass: fact_check, verdict: holds }\n",
            "    fields:\n",
            "      status: { type: select, options: [draft, ready, done, closed], default: draft, required: true }\n",
            "      schedule:\n",
            "        type: object\n",
            "        properties:\n",
            "          due_date: { type: date, required: true }\n",
            "          dedupe_key: { type: text }\n",
            "      verdicts:\n",
            "        type: list\n",
            "        items:\n",
            "          type: object\n",
            "          properties:\n",
            "            pass: { type: text, required: true }\n",
            "            verdict: { type: select, options: [holds, fails], required: true }\n",
        );
        let parsed = KbSchema::parse_yaml(valid_yaml).unwrap();
        let rp = &parsed.types["review_packet"];
        let sm = rp.state_machine.as_ref().unwrap();
        assert_eq!(sm.state_requirements["ready"].len(), 2);
        assert!(sm.state_requirements["ready"][0].non_empty);
        assert_eq!(
            rp.unique_while_open
                .as_ref()
                .unwrap()
                .effective_settled_states(Some(sm)),
            &["done".to_owned(), "closed".to_owned()]
        );

        let bad_state = valid_yaml.replace("ready:\n", "bogus_state:\n");
        assert!(KbSchema::parse_yaml(&bad_state).is_err());

        let bad_dedupe_state = valid_yaml.replace(
            "path: schedule.dedupe_key\n",
            "path: schedule.dedupe_key\n      settled_states: [nonexistent]\n",
        );
        assert!(KbSchema::parse_yaml(&bad_dedupe_state).is_err());

        let bad_props = concat!(
            "version: 2\nname: bad\ntypes:\n  ask:\n    fields:\n",
            "      note: { type: text, properties: { a: { type: text } } }\n",
        );
        assert!(KbSchema::parse_yaml(bad_props).is_err());
    }
}
