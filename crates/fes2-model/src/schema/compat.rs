//! Format-1 `kb.yaml` compatibility helpers: field-type synonyms, unknown field-type fallback,
//! opt-in strict field resolution, `meta_format_version` degradation, and schema-less defaults.

use crate::error::{ErrorCode, FesError};
use crate::schema::{EpistemicRole, FieldItemSpec, FieldSpec, FieldType, KbSchema, TypeSpec};
use crate::version::CURRENT_META_FORMAT_VERSION;
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

/// Known top-level `kb.yaml` keys stored in `KbSchema.extra` that are recognized by FeS2 or
/// ADR-0055 and therefore should NOT trigger an `unknown_schema_key` lint warning.
const RECOGNIZED_EXTRA_TOP_LEVEL_KEYS: &[&str] = &["cold_copy_strip_sections", "pack", "search"];

/// Recorded unknown `type:` name encountered on a Format-1 `kb.yaml` field (degraded to `Text`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownFieldType {
    pub type_name: String,
    pub field_path: String,
    pub raw_type: String,
}

/// Maps canonical FeS2 and Format-1 `kb.yaml` field type names to [`FieldType`].
pub fn parse_known_field_type(raw: &str) -> Option<FieldType> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "text" | "string" => Some(FieldType::Text),
        "number" | "integer" | "int" | "float" => Some(FieldType::Number),
        "boolean" | "checkbox" | "bool" => Some(FieldType::Boolean),
        "date" => Some(FieldType::Date),
        "timestamp" | "datetime" => Some(FieldType::Timestamp),
        "select" => Some(FieldType::Select),
        "sequence" => Some(FieldType::Sequence),
        "list" | "multi-select" | "multi_select" | "tags" => Some(FieldType::List),
        "object" => Some(FieldType::Object),
        "ref" | "object-ref" | "object_ref" => Some(FieldType::Ref),
        "ref_list" | "ref-list" => Some(FieldType::RefList),
        "any" => Some(FieldType::Any),
        _ => None,
    }
}

/// Infers the standard truth-functional epistemic role for well-known relation names.
pub fn default_epistemic_role(relation_name: &str) -> Option<EpistemicRole> {
    match relation_name {
        "supports" | "corroborates" | "evidences" => Some(EpistemicRole::Supports),
        "contradicts" | "refutes" | "challenges" => Some(EpistemicRole::Contradicts),
        "depends_on" | "rests_on" | "premises" => Some(EpistemicRole::DependsOn),
        "supersedes" => Some(EpistemicRole::Supersedes),
        _ => None,
    }
}

/// Deserializes select/enum options while accepting YAML scalar numbers or booleans as strings.
fn deserialize_scalar_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Vec::<serde_json::Value>::deserialize(deserializer)?
        .into_iter()
        .map(|item| match item {
            serde_json::Value::String(s) => Ok(s),
            serde_json::Value::Number(n) => Ok(n.to_string()),
            serde_json::Value::Bool(b) => Ok(b.to_string()),
            serde_json::Value::Null
            | serde_json::Value::Array(_)
            | serde_json::Value::Object(_) => Err(serde::de::Error::custom(format!(
                "expected scalar option value, got {item}"
            ))),
        })
        .collect()
}

fn resolve_select_options(opts: Vec<String>, vals: Vec<String>, enums: Vec<String>) -> Vec<String> {
    if !opts.is_empty() {
        opts
    } else if !vals.is_empty() {
        vals
    } else {
        enums
    }
}

#[derive(Deserialize)]
struct RawFieldItemSpec {
    #[serde(rename = "type")]
    raw_type: String,
    #[serde(default, deserialize_with = "deserialize_scalar_string_vec")]
    options: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_scalar_string_vec")]
    values: Vec<String>,
    #[serde(
        default,
        rename = "enum",
        deserialize_with = "deserialize_scalar_string_vec"
    )]
    enum_values: Vec<String>,
    #[serde(default)]
    target_types: Vec<String>,
    #[serde(default)]
    properties: BTreeMap<String, FieldSpec>,
    #[serde(default)]
    items: Option<Box<FieldItemSpec>>,
    #[serde(flatten, default)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for FieldItemSpec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawFieldItemSpec::deserialize(deserializer)?;
        let (item_type, unknown_type_name) = match parse_known_field_type(&raw.raw_type) {
            Some(ft) => (ft, None),
            None => (FieldType::Text, Some(raw.raw_type)),
        };
        Ok(Self {
            item_type,
            options: resolve_select_options(raw.options, raw.values, raw.enum_values),
            target_types: raw.target_types,
            properties: raw.properties,
            items: raw.items,
            extra: raw.extra,
            unknown_type_name,
        })
    }
}

#[derive(Deserialize)]
struct RawFieldSpec {
    #[serde(rename = "type")]
    raw_type: String,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    detail: bool,
    #[serde(default, deserialize_with = "deserialize_scalar_string_vec")]
    options: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_scalar_string_vec")]
    values: Vec<String>,
    #[serde(
        default,
        rename = "enum",
        deserialize_with = "deserialize_scalar_string_vec"
    )]
    enum_values: Vec<String>,
    #[serde(default)]
    default: Option<serde_json::Value>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    items: Option<Box<FieldItemSpec>>,
    #[serde(default)]
    properties: BTreeMap<String, FieldSpec>,
    #[serde(default)]
    target_types: Vec<String>,
    #[serde(default)]
    inverse: Option<String>,
    #[serde(flatten, default)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for FieldSpec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawFieldSpec::deserialize(deserializer)?;
        let (field_type, unknown_type_name) = match parse_known_field_type(&raw.raw_type) {
            Some(ft) => (ft, None),
            None => (FieldType::Text, Some(raw.raw_type)),
        };
        Ok(Self {
            field_type,
            required: raw.required,
            detail: raw.detail,
            options: resolve_select_options(raw.options, raw.values, raw.enum_values),
            default: raw.default,
            format: raw.format,
            items: raw.items,
            properties: raw.properties,
            target_types: raw.target_types,
            inverse: raw.inverse,
            extra: raw.extra,
            unknown_type_name,
        })
    }
}

#[derive(Deserialize)]
struct RawTypeSpec {
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    id_template: Option<String>,
    #[serde(default)]
    default_path: Option<String>,
    #[serde(default)]
    enforce_path: bool,
    #[serde(default)]
    strict_fields: Option<bool>,
    #[serde(default)]
    allow_undeclared_fields: Option<bool>,
    #[serde(default)]
    protocols: Option<serde_json::Value>,
    #[serde(default)]
    slots: Option<serde_json::Value>,
    #[serde(default)]
    state_machine: Option<crate::schema::StateMachineSpec>,
    #[serde(default)]
    unique_while_open: Option<crate::schema::DedupeSpec>,
    #[serde(default)]
    meta_fields: Option<crate::meta::decl::MetaFieldsConfig>,
    #[serde(default)]
    fields: BTreeMap<String, FieldSpec>,
    #[serde(flatten, default)]
    extra: BTreeMap<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for TypeSpec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawTypeSpec::deserialize(deserializer)?;
        let protocols =
            crate::protocol_bindings::parse::parse_protocol_bindings(raw.protocols, raw.slots)
                .map_err(serde::de::Error::custom)?;
        Ok(Self {
            description: raw.description,
            aliases: raw.aliases,
            id_template: raw.id_template,
            default_path: raw.default_path,
            enforce_path: raw.enforce_path,
            strict_fields: raw.strict_fields,
            allow_undeclared_fields: raw.allow_undeclared_fields,
            protocols,
            state_machine: raw.state_machine,
            unique_while_open: raw.unique_while_open,
            meta_fields: raw.meta_fields,
            fields: raw.fields,
            extra: raw.extra,
        })
    }
}

/// Deserializes `types:` map while gracefully treating `types: null` or `null` / empty type
/// blocks (`note:`) as empty maps / empty [`TypeSpec`] values.
pub(crate) fn deserialize_types_map<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, TypeSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<BTreeMap<String, Option<TypeSpec>>>::deserialize(deserializer)?
        .unwrap_or_default();
    Ok(raw
        .into_iter()
        .map(|(k, v)| (k, v.unwrap_or_default()))
        .collect())
}

/// Collects every unknown field type encountered while parsing `types` (including nested
/// `properties` and `items`).
pub(crate) fn collect_unknown_field_types(
    types: &BTreeMap<String, TypeSpec>,
) -> Vec<UnknownFieldType> {
    let mut out = Vec::new();
    for (type_name, tspec) in types {
        for (field_name, fspec) in &tspec.fields {
            collect_field_unknowns(type_name, field_name, fspec, &mut out);
        }
    }
    out
}

fn collect_field_unknowns(
    type_name: &str,
    field_path: &str,
    fspec: &FieldSpec,
    out: &mut Vec<UnknownFieldType>,
) {
    if let Some(raw) = &fspec.unknown_type_name {
        out.push(UnknownFieldType {
            type_name: type_name.to_owned(),
            field_path: field_path.to_owned(),
            raw_type: raw.clone(),
        });
    }
    for (prop_name, prop_spec) in &fspec.properties {
        collect_field_unknowns(
            type_name,
            &format!("{field_path}.{prop_name}"),
            prop_spec,
            out,
        );
    }
    if let Some(item_spec) = &fspec.items {
        collect_item_unknowns(type_name, &format!("{field_path}[]"), item_spec, out);
    }
}

fn collect_item_unknowns(
    type_name: &str,
    item_path: &str,
    item_spec: &FieldItemSpec,
    out: &mut Vec<UnknownFieldType>,
) {
    if let Some(raw) = &item_spec.unknown_type_name {
        out.push(UnknownFieldType {
            type_name: type_name.to_owned(),
            field_path: item_path.to_owned(),
            raw_type: raw.clone(),
        });
    }
    for (prop_name, prop_spec) in &item_spec.properties {
        collect_field_unknowns(
            type_name,
            &format!("{item_path}.{prop_name}"),
            prop_spec,
            out,
        );
    }
    if let Some(inner) = &item_spec.items {
        collect_item_unknowns(type_name, &format!("{item_path}[]"), inner, out);
    }
}

/// Default directory ignore globs applied to schema-less KBs (no `kb.yaml`) so non-KB build,
/// dependency, and VCS trees are never walked or indexed.
pub const DEFAULT_SCHEMALESS_IGNORE_GLOBS: &[&str] = &[
    "**/target/**",
    "**/node_modules/**",
    "**/.venv/**",
    "**/venv/**",
    "**/dist/**",
    "**/build/**",
    "**/__pycache__/**",
    "**/.git/**",
    "**/.hg/**",
    "**/.svn/**",
    "**/.next/**",
    "**/.nuxt/**",
    "**/.cargo/**",
    "**/vendor/**",
];

impl KbSchema {
    /// Constructs an implicit empty Format-1 schema for a directory with no `kb.yaml`.
    pub fn schemaless(name: impl Into<String>) -> Self {
        Self {
            version: 1,
            schema_version: None,
            meta_format_version: None,
            meta_fields: None,
            name: name.into(),
            description: None,
            read_only: false,
            strict_fields: None,
            allow_undeclared_fields: None,
            ignore_globs: DEFAULT_SCHEMALESS_IGNORE_GLOBS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            epistemic: crate::schema::EpistemicPolicySpec::default(),
            context: BTreeMap::new(),
            relations: BTreeMap::new(),
            types: BTreeMap::new(),
            orient_profiles: BTreeMap::new(),
            archives: BTreeMap::new(),
            extra: BTreeMap::new(),
            is_schemaless: true,
            unknown_field_types: Vec::new(),
            refused_meta_fields: Vec::new(),
        }
    }

    /// Returns `true` when this KB is Format 1 (`version: 1`, omitted `version:`, or schema-less).
    pub fn is_format1(&self) -> bool {
        self.version <= 1 || self.is_schemaless
    }

    /// Resolves a canonical type name or declared type alias to its canonical type name.
    pub fn resolve_type_name<'a>(&'a self, name: &str) -> Option<&'a str> {
        self.resolve_type(name).map(|(canon, _)| canon)
    }

    /// Resolves a canonical type name or declared alias to `(canonical_name, &TypeSpec)`.
    pub fn resolve_type<'a>(&'a self, name: &str) -> Option<(&'a str, &'a TypeSpec)> {
        if let Some((canon, tspec)) = self.types.get_key_value(name) {
            return Some((canon.as_str(), tspec));
        }
        self.types.iter().find_map(|(canon, tspec)| {
            tspec
                .aliases
                .iter()
                .any(|a| a == name)
                .then_some((canon.as_str(), tspec))
        })
    }

    /// Looks up a `TypeSpec` by either its canonical type name or any declared alias.
    pub fn get_type_spec(&self, name: &str) -> Option<&TypeSpec> {
        self.resolve_type(name).map(|(_, ts)| ts)
    }

    /// Returns the canonical type name and all declared aliases for `name` (whether `name` is
    /// the canonical spelling or one of its aliases), or empty if unknown.
    pub fn type_and_aliases<'a>(&'a self, name: &str) -> Vec<&'a str> {
        let Some((canon, tspec)) = self.resolve_type(name) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(1 + tspec.aliases.len());
        out.push(canon);
        for alias in &tspec.aliases {
            if !out.contains(&alias.as_str()) {
                out.push(alias.as_str());
            }
        }
        out
    }

    /// Validates that declared `aliases` on `types.*` are non-empty and never collide with
    /// any canonical type name or another alias.
    pub(crate) fn validate_type_aliases(&self) -> Result<(), FesError> {
        let mut seen: BTreeMap<&str, &str> = BTreeMap::new();
        for (type_name, tspec) in &self.types {
            for raw_alias in &tspec.aliases {
                let alias = raw_alias.trim();
                if alias.is_empty() || alias != raw_alias {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("type '{type_name}' declares invalid empty or whitespace-padded alias '{raw_alias}'"),
                    ));
                }
                if self.types.contains_key(alias) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("type '{type_name}' alias '{alias}' collides with canonical type '{alias}'"),
                    ));
                }
                if let Some(prev_type) = seen.insert(alias, type_name.as_str()) {
                    return Err(FesError::new(
                        ErrorCode::SchemaMismatch,
                        format!("type '{type_name}' alias '{alias}' collides with alias already declared on type '{prev_type}'"),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Resolves whether undeclared frontmatter fields are strictly rejected for `entry_type`.
    ///
    /// Precedence: per-type `strict_fields` / `allow_undeclared_fields`, then KB-level
    /// `strict_fields` / `allow_undeclared_fields`, then format default (`false` for Format 1 /
    /// schema-less per ADR-0055 Decision 6.4; `true` for legacy FeS2 `version: 2`).
    pub fn is_strict_fields(&self, entry_type: Option<&str>) -> bool {
        if let Some(tspec) = entry_type.and_then(|t| self.get_type_spec(t)) {
            if let Some(strict) = tspec.strict_fields {
                return strict;
            }
            if let Some(allow) = tspec.allow_undeclared_fields {
                return !allow;
            }
        }
        if let Some(strict) = self.strict_fields {
            return strict;
        }
        if let Some(allow) = self.allow_undeclared_fields {
            return !allow;
        }
        !self.is_format1()
    }

    /// Returns parsed, deduplicated effective `meta_fields` declarations for `entry_type`
    /// per ADR-0055 #15 & 2026-12-20 ruling:
    /// - Omitted on both KB and type -> empty (no opt-in; nothing moves).
    /// - Per-type `meta_fields` overrides KB-level `meta_fields` (`[]` opts a type back out even
    ///   when top-level `meta_fields: defaults` is configured).
    /// - `defaults` expands conservatively (`created_at`, `updated_at`, `reviews`, `qa_assessments`
    ///   on every type; plus `status_change_log`, `agent_context`, `evidence`, `checkpoints` on
    ///   `task`; zero split sub-keys).
    pub fn effective_meta_fields(
        &self,
        entry_type: Option<&str>,
    ) -> Vec<crate::meta::decl::MetaFieldDecl> {
        let tspec = entry_type.and_then(|t| self.types.get(t));
        let is_task = entry_type.is_some_and(|t| t.eq_ignore_ascii_case("task"));
        let chosen = tspec
            .and_then(|t| t.meta_fields.as_ref())
            .or(self.meta_fields.as_ref());
        let raw = match chosen {
            None | Some(crate::meta::decl::MetaFieldsConfig::Invalid { .. }) => return Vec::new(),
            Some(crate::meta::decl::MetaFieldsConfig::Defaults) => {
                crate::meta::decl::default_meta_fields_for_type(is_task)
            }
            Some(crate::meta::decl::MetaFieldsConfig::Explicit(list)) => list.clone(),
        };
        crate::meta::decl_tolerant::parse_meta_field_list_tolerant("kb.yaml", &raw).0
    }

    /// Returns `true` when any KB-level or per-type `meta_fields` opt-in is active.
    pub fn has_declared_meta_fields(&self) -> bool {
        let kb_opted_in = self
            .meta_fields
            .as_ref()
            .is_some_and(|c| !c.is_empty_explicit());
        kb_opted_in
            || self.types.values().any(|t| {
                t.meta_fields
                    .as_ref()
                    .is_some_and(|c| !c.is_empty_explicit())
            })
    }

    /// Returns `true` when `kb.yaml` declares a `meta_format_version` unsupported by this binary.
    pub fn has_unsupported_meta_format(&self) -> bool {
        self.meta_format_version
            .is_some_and(|v| v == 0 || v > CURRENT_META_FORMAT_VERSION)
    }

    /// Formats a clear degradation warning when `meta_format_version` is unsupported (ADR-0055 #4).
    pub fn unsupported_meta_format_warning(&self, kb_name: &str) -> Option<String> {
        let ver = self.meta_format_version?;
        if ver >= 1 && ver <= CURRENT_META_FORMAT_VERSION {
            return None;
        }
        Some(format!(
            "KB '{kb_name}' declares unsupported meta_format_version: {ver} \
             (max supported: {CURRENT_META_FORMAT_VERSION}); \
             reading Markdown entries normally and skipping .kb/meta/ records"
        ))
    }

    /// Returns unrecognized top-level keys preserved in `extra` (excluding FeS2/ADR-0055 keys).
    pub fn unknown_top_level_keys(&self) -> Vec<&str> {
        self.extra
            .keys()
            .map(String::as_str)
            .filter(|k| !RECOGNIZED_EXTRA_TOP_LEVEL_KEYS.contains(k))
            .collect()
    }

    pub(crate) fn validate_strictness_flags(&self) -> Result<(), FesError> {
        check_strictness_pair("kb.yaml", self.strict_fields, self.allow_undeclared_fields)?;
        for (tname, tspec) in &self.types {
            check_strictness_pair(
                &format!("type '{tname}'"),
                tspec.strict_fields,
                tspec.allow_undeclared_fields,
            )?;
        }
        Ok(())
    }

    pub(crate) fn validate_unknown_field_types(&self) -> Result<(), FesError> {
        if self.version >= 2 {
            if let Some(first) = self.unknown_field_types.first() {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "type '{}' field '{}' uses unsupported field type '{}'",
                        first.type_name, first.field_path, first.raw_type
                    ),
                ));
            }
        }
        Ok(())
    }
}

fn check_strictness_pair(
    scope: &str,
    strict_fields: Option<bool>,
    allow_undeclared_fields: Option<bool>,
) -> Result<(), FesError> {
    if let (Some(strict), Some(allow)) = (strict_fields, allow_undeclared_fields) {
        if strict == allow {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{scope} sets contradicting strict_fields={strict} and allow_undeclared_fields={allow}"
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "compat_tests.rs"]
mod tests;
