//! Format-1 `kb.yaml` compatibility helpers: field-type synonyms, unknown field-type fallback,
//! opt-in strict field resolution, `meta_format_version` degradation, and schema-less defaults.

use crate::error::{ErrorCode, FesError};
use crate::schema::{EpistemicRole, FieldItemSpec, FieldSpec, FieldType, KbSchema, TypeSpec};
use crate::version::CURRENT_META_FORMAT_VERSION;
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;

/// Known top-level `kb.yaml` keys stored in `KbSchema.extra` that are recognized by FeS2 or
/// ADR-0055 and therefore should NOT trigger an `unknown_schema_key` lint warning.
const RECOGNIZED_EXTRA_TOP_LEVEL_KEYS: &[&str] = &["cold_copy_strip_sections"];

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

#[derive(Deserialize)]
struct RawFieldItemSpec {
    #[serde(rename = "type")]
    raw_type: String,
    #[serde(default, alias = "values")]
    options: Vec<String>,
    #[serde(default)]
    target_types: Vec<String>,
    #[serde(default)]
    properties: BTreeMap<String, FieldSpec>,
    #[serde(default)]
    items: Option<Box<FieldItemSpec>>,
    #[serde(flatten, default)]
    extra: BTreeMap<String, serde_yaml::Value>,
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
            options: raw.options,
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
    #[serde(default, alias = "values")]
    options: Vec<String>,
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
    extra: BTreeMap<String, serde_yaml::Value>,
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
            options: raw.options,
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
            ignore_globs: Vec::new(),
            epistemic: crate::schema::EpistemicPolicySpec::default(),
            context: BTreeMap::new(),
            relations: BTreeMap::new(),
            types: BTreeMap::new(),
            orient_profiles: BTreeMap::new(),
            archives: BTreeMap::new(),
            extra: BTreeMap::new(),
            is_schemaless: true,
            unknown_field_types: Vec::new(),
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
    /// per ADR-0055 #15:
    /// - Omitted on both KB and type -> empty (no opt-in; nothing moves).
    /// - Per-type `meta_fields` overrides KB-level `meta_fields` (`[]` opts a type back out even
    ///   when top-level `meta_fields: defaults` is configured).
    /// - `defaults` expands to core defaults (`reviews`, `qa_assessments`, split/log defaults) plus
    ///   `checkpoints` on `task` / `claimable` types.
    pub fn effective_meta_fields(
        &self,
        entry_type: Option<&str>,
    ) -> Vec<crate::meta_decl::MetaFieldDecl> {
        let tspec = entry_type.and_then(|t| self.types.get(t));
        let is_task_or_claimable = entry_type.is_some_and(|t| t.eq_ignore_ascii_case("task"))
            || tspec.is_some_and(|t| t.protocols.contains_key("claimable"));
        let chosen = tspec
            .and_then(|t| t.meta_fields.as_ref())
            .or(self.meta_fields.as_ref());
        let raw = match chosen {
            None => return Vec::new(),
            Some(crate::meta_decl::MetaFieldsConfig::Defaults) => {
                crate::meta_decl::default_meta_fields_for_type(is_task_or_claimable)
            }
            Some(crate::meta_decl::MetaFieldsConfig::Explicit(list)) => list.clone(),
        };
        crate::meta_decl::parse_and_validate_meta_field_list("kb.yaml", &raw).unwrap_or_default()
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
mod tests {
    use super::parse_known_field_type;
    use crate::{ErrorCode, FieldType, KbSchema, CURRENT_META_FORMAT_VERSION};

    #[test]
    fn parses_format1_schema_version_as_author_counter_and_preserves_unknown_keys() {
        let yaml = concat!(
            "schema_version: 2\n",
            "name: my-f1-kb\n",
            "extensions: [software-kb]\n",
            "templates:\n",
            "  note: _templates/note.md\n",
            "types:\n",
            "  note:\n",
            "    fields:\n",
            "      done: { type: checkbox }\n",
            "      created_at: { type: datetime }\n",
            "      owner: { type: object-ref }\n",
            "      labels: { type: multi-select, options: [a, b] }\n",
            "      label_str: { type: string }\n",
            "      keywords: { type: tags }\n",
            "      fancy: { type: custom_widget, custom_opt: 42 }\n",
        );
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        assert_eq!(schema.version, 1, "absent version must default to Format 1");
        assert!(schema.is_format1());
        assert_eq!(schema.schema_version, Some(serde_yaml::Value::from(2)));
        assert!(!schema.is_strict_fields(Some("note")));
        assert!(schema.extra.contains_key("extensions"));
        assert!(schema.extra.contains_key("templates"));
        assert_eq!(
            schema.unknown_top_level_keys(),
            vec!["extensions", "templates"]
        );

        let fields = &schema.types["note"].fields;
        assert_eq!(fields["done"].field_type, FieldType::Boolean);
        assert_eq!(fields["created_at"].field_type, FieldType::Timestamp);
        assert_eq!(fields["owner"].field_type, FieldType::Ref);
        assert_eq!(fields["labels"].field_type, FieldType::List);
        assert_eq!(fields["labels"].options, vec!["a", "b"]);
        assert_eq!(fields["label_str"].field_type, FieldType::Text);
        assert_eq!(fields["keywords"].field_type, FieldType::List);
        assert_eq!(fields["fancy"].field_type, FieldType::Text);
        assert_eq!(schema.unknown_field_types.len(), 1);
        assert_eq!(schema.unknown_field_types[0].raw_type, "custom_widget");
        assert_eq!(schema.unknown_field_types[0].field_path, "fancy");

        // Round-trip preserves unknown keys.
        let serialized = serde_yaml::to_string(&schema).unwrap();
        assert!(serialized.contains("extensions:"));
        assert!(serialized.contains("templates:"));
        assert!(serialized.contains("custom_opt:"));
    }

    #[test]
    fn strict_fields_precedence_and_meta_format_version_degradation() {
        let yaml = concat!(
            "version: 1\n",
            "meta_format_version: 99\n",
            "name: mixed\n",
            "strict_fields: true\n",
            "types:\n",
            "  strict_type:\n",
            "    fields: {}\n",
            "  loose_type:\n",
            "    allow_undeclared_fields: true\n",
            "    fields: {}\n",
        );
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        assert!(schema.is_strict_fields(Some("strict_type")));
        assert!(!schema.is_strict_fields(Some("loose_type")));
        assert!(schema.has_unsupported_meta_format());
        let warn = schema.unsupported_meta_format_warning("mixed").unwrap();
        assert!(warn.contains("99"));
        assert!(warn.contains(&CURRENT_META_FORMAT_VERSION.to_string()));

        // V2 rejects unknown field types while Format 1 degrades to Text.
        let bad_v2 = "version: 2\nname: v2\ntypes:\n  note:\n    fields:\n      x: { type: custom_widget }\n";
        let err = KbSchema::parse_yaml(bad_v2).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);

        assert_eq!(parse_known_field_type("object_ref"), Some(FieldType::Ref));
        assert_eq!(
            parse_known_field_type("multi_select"),
            Some(FieldType::List)
        );
        assert_eq!(parse_known_field_type("checkbox"), Some(FieldType::Boolean));
        assert_eq!(
            parse_known_field_type("datetime"),
            Some(FieldType::Timestamp)
        );
        assert_eq!(parse_known_field_type("unknown_xyz"), None);
    }

    #[test]
    fn parses_and_validates_ignore_globs_and_matches_paths() {
        let valid = concat!(
            "version: 2\n",
            "name: filtered\n",
            "ignore_globs:\n",
            "  - \"**/README*.md\"\n",
            "  - \"**/*.PROVENANCE.md\"\n",
            "  - \"datasets/**\"\n",
            "types:\n",
            "  note:\n",
            "    fields: {}\n",
        );
        let schema = KbSchema::parse_yaml(valid).unwrap();
        assert_eq!(schema.ignore_globs.len(), 3);
        assert!(schema.is_ignored_path("README-notes.md"));
        assert!(schema.is_ignored_path("sub/README_1.md"));
        assert!(schema.is_ignored_path("claims/c1.PROVENANCE.md"));
        assert!(schema.is_ignored_path("datasets/raw/table.md"));
        assert!(schema.is_ignored_dir("datasets"));
        assert!(schema.is_ignored_dir("datasets/raw"));
        assert!(!schema.is_ignored_path("notes/normal.md"));
        assert!(!schema.is_ignored_dir("notes"));

        for bad_glob in [
            "\"\"",
            "\"   \"",
            "\"docs/[unclosed\"",
            "\"../escape/*.md\"",
            "\"/etc/*.md\"",
        ] {
            let bad_yaml = format!("version: 2\nname: bad\nignore_globs: [{bad_glob}]\ntypes:\n  note:\n    fields: {{}}\n");
            let err = KbSchema::parse_yaml(&bad_yaml).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "glob={bad_glob}");
        }
    }

    #[test]
    fn parses_null_types_block_as_empty_map() {
        let yaml = "name: null-types\ntypes: null\n";
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        assert_eq!(schema.version, 1);
        assert!(schema.types.is_empty());
    }

    #[test]
    fn validates_and_resolves_type_aliases_and_v1_select_values() {
        let yaml = "version: 2\nname: ops\ntypes:\n  conductor-tick:\n    aliases: [conductor_tick, tick]\n    fields:\n      stage: { type: select, values: [open, closed] }\n  note: { fields: {} }\n";
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        for q in ["conductor-tick", "conductor_tick", "tick"] {
            assert_eq!(schema.resolve_type_name(q), Some("conductor-tick"));
        }
        assert_eq!(schema.resolve_type_name("bogus"), None);
        assert_eq!(
            schema.type_and_aliases("conductor_tick"),
            vec!["conductor-tick", "conductor_tick", "tick"]
        );
        assert_eq!(
            schema.types["conductor-tick"].fields["stage"].options,
            vec!["open", "closed"]
        );
        for bad in [
            "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [\"\"]\n",
            "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [b]\n  b: {}\n",
            "version: 2\nname: bad\ntypes:\n  a:\n    aliases: [x]\n  b:\n    aliases: [x]\n",
        ] {
            assert_eq!(
                KbSchema::parse_yaml(bad).unwrap_err().code,
                ErrorCode::SchemaMismatch
            );
        }
    }
}
