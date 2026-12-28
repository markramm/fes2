//! `meta_fields` declarations in `kb.yaml`: which frontmatter fields, sub-keys and list-item
//! keys a KB keeps in `.kb/meta/` instead of in the entry file, and which may never move there.
//! See ADR-0055.

use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;

/// Fields that may NEVER be declared whole in `meta_fields` (ADR-0055).
/// Must match `tests/conformance/pyrite/meta-lists.json` (`never_meta`).
pub const NEVER_META_FIELDS: &[&str] = &[
    "id",
    "type",
    "title",
    "body",
    "links",
    "tags",
    "date",
    "status",
    "summary",
    "sources",
    "claims",
    "corrections",
    "aliases",
    "assignee",
    "assigned_at",
    "lifecycle",
    "_schema_version",
];

/// Closed split-list sub-keys permitted on `sources[]` (citations stay in frontmatter).
/// Must match `tests/conformance/pyrite/meta-lists.json` (`split_lists.sources`).
pub const SOURCES_CLOSED_SPLIT_KEYS: &[&str] = &[
    "verified",
    "verified_date",
    "verified_by",
    "archive_url",
    "confidence",
];

/// Closed split-list sub-keys permitted on `claims[]` (assertions stay in frontmatter).
/// Must match `tests/conformance/pyrite/meta-lists.json` (`split_lists.claims`).
pub const CLAIMS_CLOSED_SPLIT_KEYS: &[&str] =
    &["outcome", "checked", "read", "found_by", "verified_by"];

/// Never-meta keys excluded from an entry's content hash (ADR-0055 §3.2):
/// workflow state / operational fields whose change must not stale content reviews,
/// plus `"body"` which is hashed separately at the top level.
pub const CONTENT_HASH_EXCLUDED_NEVER_META: &[&str] = &[
    "body",
    "status",
    "assignee",
    "assigned_at",
    "lifecycle",
    "_schema_version",
];

/// Named writer tokens permitted in `meta_fields`. See ADR-0055.
pub const META_WRITER_TOKENS: &[&str] = &["checkpoints", "reviews", "qa_assessments"];

/// Core default `meta_fields` declarations applied by `meta_fields: defaults` on every type
/// (a deliberately short list with no list-item sub-keys). See ADR-0055.
pub const DEFAULT_META_FIELDS: &[&str] = &["created_at", "updated_at", "reviews", "qa_assessments"];

/// Additional default `meta_fields` declarations applied by `meta_fields: defaults` on `task`
/// entries. See ADR-0055.
pub const DEFAULT_TASK_META_FIELDS: &[&str] = &[
    "status_change_log",
    "agent_context",
    "evidence",
    "checkpoints",
];

/// Returns `true` when `token` names one of the three writer tokens
/// (`checkpoints`, `reviews`, `qa_assessments`).
pub fn is_meta_writer_token(token: &str) -> bool {
    let folded = fold_canonical_key(token);
    META_WRITER_TOKENS.contains(&folded.as_str())
}

/// Returns the conservative default `meta_fields` declaration list for a type:
/// `created_at`, `updated_at`, `reviews`, `qa_assessments` on every type, plus
/// `status_change_log`, `agent_context`, `evidence`, `checkpoints` on `task` types.
pub fn default_meta_fields_for_type(is_task: bool) -> Vec<String> {
    let cap = DEFAULT_META_FIELDS.len()
        + if is_task {
            DEFAULT_TASK_META_FIELDS.len()
        } else {
            0
        };
    let mut out = Vec::with_capacity(cap);
    out.extend(DEFAULT_META_FIELDS.iter().map(|s| (*s).to_owned()));
    if is_task {
        out.extend(DEFAULT_TASK_META_FIELDS.iter().map(|s| (*s).to_owned()));
    }
    out
}

/// Configuration value for top-level or per-type `meta_fields:` in `kb.yaml` (see ADR-0055):
/// - Omitted (`None`): no opt-in; nothing moves out of frontmatter.
/// - `defaults`: opts into the core and plugin defaults (`checkpoints` on tasks/claimable types,
///   `reviews`, `qa_assessments`, and standard split/log defaults).
/// - `[...]`: explicit list replacing defaults (`[]` opts a type back out even under top-level `defaults`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetaFieldsConfig {
    Defaults,
    Explicit(Vec<String>),
    Invalid { raw: String, reason: String },
}

impl MetaFieldsConfig {
    /// Returns `true` when explicitly configured as an empty opt-out list (`[]`).
    pub fn is_empty_explicit(&self) -> bool {
        matches!(self, Self::Explicit(list) if list.is_empty())
    }
}

impl Serialize for MetaFieldsConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Defaults => serializer.serialize_str("defaults"),
            Self::Explicit(list) => list.serialize(serializer),
            Self::Invalid { raw, .. } => serializer.serialize_str(raw),
        }
    }
}

impl<'de> Deserialize<'de> for MetaFieldsConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let val = serde_json::Value::deserialize(deserializer)?;
        match val {
            serde_json::Value::String(s) if s.trim().eq_ignore_ascii_case("defaults") => {
                Ok(Self::Defaults)
            }
            serde_json::Value::String(other) => Ok(Self::Invalid {
                reason: format!(
                    "invalid meta_fields string '{other}'; expected 'defaults' or a list of field declarations"
                ),
                raw: other,
            }),
            serde_json::Value::Array(seq) => {
                let mut out = Vec::with_capacity(seq.len());
                for item in seq {
                    let Some(s) = item.as_str() else {
                        return Ok(Self::Invalid {
                            raw: item.to_string(),
                            reason: "meta_fields list entries must be strings".to_owned(),
                        });
                    };
                    out.push(s.to_owned());
                }
                Ok(Self::Explicit(out))
            }
            serde_json::Value::Null
            | serde_json::Value::Bool(_)
            | serde_json::Value::Number(_)
            | serde_json::Value::Object(_) => Ok(Self::Invalid {
                raw: val.to_string(),
                reason: "meta_fields must be 'defaults' or a list of field declarations".to_owned(),
            }),
        }
    }
}

/// Parsed, canonicalized `meta_fields` declaration entry from `kb.yaml`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MetaFieldDecl {
    /// Entire non-never-meta frontmatter field (e.g. `revision_log`, `status_change_log`).
    Whole(String),
    /// Dotted sub-key of a non-never-meta object field (e.g. `provenance.agent_confidence`).
    SubKey { field: String, subkeys: Vec<String> },
    /// List-item sub-key (e.g. `sources[].verified`, `claims[].outcome`, `reviews[].score`).
    ListItemSubKey { field: String, subkey: String },
}

impl MetaFieldDecl {
    /// Returns the top-level frontmatter field name affected by this declaration.
    pub fn root_field(&self) -> &str {
        match self {
            Self::Whole(f)
            | Self::SubKey { field: f, .. }
            | Self::ListItemSubKey { field: f, .. } => f.as_str(),
        }
    }

    /// Returns the canonical string form of this declaration.
    pub fn canonical_string(&self) -> String {
        match self {
            Self::Whole(f) => f.clone(),
            Self::SubKey { field, subkeys } => format!("{field}.{}", subkeys.join(".")),
            Self::ListItemSubKey { field, subkey } => format!("{field}[].{subkey}"),
        }
    }
}

/// Returns `true` when canonical key `field` is on the never-meta list (`NEVER_META_FIELDS`).
pub fn is_never_meta_field(field: &str) -> bool {
    let folded = fold_canonical_key(field);
    NEVER_META_FIELDS.contains(&folded.as_str())
}

/// Returns the closed split-list sub-keys allowed for `field` (empty for fields without a closed list).
pub fn closed_split_keys_for_field(field: &str) -> &'static [&'static str] {
    match fold_canonical_key(field).as_str() {
        "sources" => SOURCES_CLOSED_SPLIT_KEYS,
        "claims" => CLAIMS_CLOSED_SPLIT_KEYS,
        _ => &[],
    }
}

/// Folds whitespace, ASCII case, repeated `metadata.` prefixes, and well-known key aliases
/// (e.g. `_schema-version` -> `_schema_version`) into a canonical identifier.
pub fn fold_canonical_key(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    loop {
        let stripped = s.strip_prefix("metadata.").map(str::trim);
        match stripped {
            Some(rest) if !rest.is_empty() => s = rest.to_owned(),
            _ => break,
        }
    }
    if s == "_schema-version" {
        return "_schema_version".to_owned();
    }
    s
}

/// Parses and validates a single `meta_fields` declaration string
/// (canonical key folding, never-meta refusal, and closed split-lists). See ADR-0055.
pub fn parse_and_validate_meta_field_decl(
    scope: &str,
    raw: &str,
) -> Result<MetaFieldDecl, FesError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{scope}: meta_fields declaration cannot be empty"),
        ));
    }

    // Strip repeated leading `metadata.` prefixes case-insensitively before splitting syntax.
    let mut folded_raw = trimmed.to_owned();
    loop {
        let lower = folded_raw.to_ascii_lowercase();
        if lower.starts_with("metadata.") {
            folded_raw = folded_raw["metadata.".len()..].trim().to_owned();
            if folded_raw.is_empty() {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    format!(
                        "{scope}: meta_fields declaration '{raw}' has empty key after 'metadata.'"
                    ),
                ));
            }
        } else {
            break;
        }
    }

    if let Some((lhs_raw, rhs_raw)) = split_list_item_syntax(&folded_raw) {
        return validate_list_item_decl(scope, raw, lhs_raw, rhs_raw);
    }

    if folded_raw.contains('[') || folded_raw.contains(']') {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: invalid meta_fields syntax '{raw}'; list-item splits must use '<field>[].<subkey>'"
            ),
        ));
    }

    if folded_raw.contains('.') {
        return validate_dotted_subkey_decl(scope, raw, &folded_raw);
    }

    let field = fold_canonical_key(&folded_raw);
    validate_identifier_segment(scope, raw, &field)?;
    if NEVER_META_FIELDS.contains(&field.as_str()) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: meta_fields declaration '{raw}' targets never-meta field '{field}', which cannot be moved as a whole field"
            ),
        ));
    }
    Ok(MetaFieldDecl::Whole(field))
}

fn split_list_item_syntax(raw: &str) -> Option<(&str, &str)> {
    let open = raw.find('[')?;
    let after_open = &raw[open + 1..];
    let close_rel = after_open.find(']')?;
    // Require exact `[]` with no whitespace or tokens inside brackets.
    if !after_open[..close_rel].is_empty() {
        return None;
    }
    let lhs = raw[..open].trim();
    let tail = after_open[close_rel + 1..].trim();
    let rhs = tail.strip_prefix('.')?.trim();
    Some((lhs, rhs))
}

fn validate_list_item_decl(
    scope: &str,
    raw: &str,
    lhs_raw: &str,
    rhs_raw: &str,
) -> Result<MetaFieldDecl, FesError> {
    if lhs_raw.is_empty() || rhs_raw.is_empty() || rhs_raw.contains('[') || rhs_raw.contains(']') {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: invalid meta_fields list-item syntax '{raw}'; expected '<field>[].<subkey>'"
            ),
        ));
    }
    let field = fold_canonical_key(lhs_raw);
    let subkey = rhs_raw.trim().to_ascii_lowercase();
    validate_identifier_segment(scope, raw, &field)?;
    validate_identifier_segment(scope, raw, &subkey)?;
    let allowed = closed_split_keys_for_field(&field);
    if allowed.is_empty() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: meta_fields list-item split '{raw}' is not permitted on '{field}' (only fields with a closed split-list — sources[] and claims[] — allow '[].<subkey>')"
            ),
        ));
    }
    if !allowed.contains(&subkey.as_str()) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: meta_fields sub-key '{subkey}' is not in the closed split-list for '{field}' (allowed: {})",
                allowed.join(", ")
            ),
        ));
    }
    Ok(MetaFieldDecl::ListItemSubKey { field, subkey })
}

fn validate_dotted_subkey_decl(
    scope: &str,
    raw: &str,
    folded_raw: &str,
) -> Result<MetaFieldDecl, FesError> {
    let parts: Vec<&str> = folded_raw.split('.').collect();
    if parts.len() < 2 || parts.iter().any(|p| p.trim().is_empty()) {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{scope}: invalid dotted meta_fields path '{raw}'"),
        ));
    }
    let field = fold_canonical_key(parts[0]);
    validate_identifier_segment(scope, raw, &field)?;
    let mut subkeys = Vec::with_capacity(parts.len() - 1);
    for seg in &parts[1..] {
        let clean = seg.trim().to_ascii_lowercase();
        validate_identifier_segment(scope, raw, &clean)?;
        subkeys.push(clean);
    }
    if NEVER_META_FIELDS.contains(&field.as_str()) {
        let allowed = closed_split_keys_for_field(&field);
        if allowed.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{scope}: meta_fields declaration '{raw}' targets never-meta field '{field}', which permits no sub-key splits"
                ),
            ));
        }
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: meta_fields declaration '{raw}' on never-meta list field '{field}' requires list-item syntax '{field}[].<subkey>' (allowed: {})",
                allowed.join(", ")
            ),
        ));
    }
    Ok(MetaFieldDecl::SubKey { field, subkeys })
}

fn validate_identifier_segment(scope: &str, raw: &str, seg: &str) -> Result<(), FesError> {
    if seg.is_empty()
        || !seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{scope}: invalid identifier '{seg}' in meta_fields declaration '{raw}'"),
        ));
    }
    Ok(())
}

/// Validates an optional `MetaFieldsConfig` (no-op for `None` and `Defaults`).
pub fn validate_meta_fields_config(
    scope: &str,
    cfg: Option<&MetaFieldsConfig>,
) -> Result<(), FesError> {
    match cfg {
        None | Some(MetaFieldsConfig::Defaults) => Ok(()),
        Some(MetaFieldsConfig::Explicit(list)) => {
            parse_and_validate_meta_field_list(scope, list)?;
            Ok(())
        }
        Some(MetaFieldsConfig::Invalid { reason, .. }) => Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!("{scope}: {reason}"),
        )),
    }
}

/// Validates a list of raw `meta_fields` declarations and returns deduplicated parsed declarations.
/// Refuses overlapping `Whole(field)` + `SubKey`/`ListItemSubKey` on the same root field.
pub fn parse_and_validate_meta_field_list(
    scope: &str,
    raw_list: &[String],
) -> Result<Vec<MetaFieldDecl>, FesError> {
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = BTreeSet::new();
    let mut whole_roots = BTreeSet::new();
    let mut subkey_roots = BTreeSet::new();
    for raw in raw_list {
        let decl = parse_and_validate_meta_field_decl(scope, raw)?;
        match &decl {
            MetaFieldDecl::Whole(f) => {
                whole_roots.insert(f.clone());
            }
            MetaFieldDecl::SubKey { field, .. } | MetaFieldDecl::ListItemSubKey { field, .. } => {
                subkey_roots.insert(field.clone());
            }
        }
        if seen.insert(decl.clone()) {
            out.push(decl);
        }
    }
    if let Some(root) = whole_roots.intersection(&subkey_roots).next() {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: meta_fields declares overlapping whole field '{root}' and sub-key split on '{root}'"
            ),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::{
        parse_and_validate_meta_field_decl, MetaFieldDecl, CLAIMS_CLOSED_SPLIT_KEYS,
        NEVER_META_FIELDS, SOURCES_CLOSED_SPLIT_KEYS,
    };
    use crate::ErrorCode;

    #[test]
    fn refuses_all_never_meta_fields_including_folded_aliases() {
        for field in NEVER_META_FIELDS {
            let err = parse_and_validate_meta_field_decl("type 'note'", field).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "field={field}");

            let prefixed = format!("  Metadata.{}  ", field.to_ascii_uppercase());
            let err2 = parse_and_validate_meta_field_decl("type 'note'", &prefixed).unwrap_err();
            assert_eq!(err2.code, ErrorCode::SchemaMismatch, "prefixed={prefixed}");
        }
        assert_eq!(
            parse_and_validate_meta_field_decl("type 'note'", "_schema-version")
                .unwrap_err()
                .code,
            ErrorCode::SchemaMismatch
        );
    }

    #[test]
    fn enforces_closed_split_lists_on_sources_claims_and_other_never_meta() {
        for key in SOURCES_CLOSED_SPLIT_KEYS {
            let decl =
                parse_and_validate_meta_field_decl("type 'claim'", &format!("sources[].{key}"))
                    .unwrap();
            assert_eq!(
                decl,
                MetaFieldDecl::ListItemSubKey {
                    field: "sources".to_owned(),
                    subkey: (*key).to_owned(),
                }
            );
        }
        for key in CLAIMS_CLOSED_SPLIT_KEYS {
            let decl = parse_and_validate_meta_field_decl(
                "type 'claim'",
                &format!("metadata.Claims[].{}", key.to_ascii_uppercase()),
            )
            .unwrap();
            assert_eq!(
                decl,
                MetaFieldDecl::ListItemSubKey {
                    field: "claims".to_owned(),
                    subkey: (*key).to_owned(),
                }
            );
        }

        for bad in [
            "sources[].url",
            "sources[].title",
            "sources[].publisher",
            "sources[]",
            "sources.verified",
            "claims[].assertion",
            "claims[].value",
            "claims[].id",
            "links[].note",
            "tags[]",
            "tags[].label",
            "corrections[].note",
            "aliases[].name",
            "status[].at",
        ] {
            let err = parse_and_validate_meta_field_decl("type 'claim'", bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "bad={bad}");
        }
    }

    #[test]
    fn allows_non_never_meta_whole_and_dotted_subkey_and_refuses_unclosed_list_splits() {
        for ok_whole in ["revision_log", "checkpoints", "reviews", "qa_assessments"] {
            assert_eq!(
                parse_and_validate_meta_field_decl("type 'draft'", ok_whole).unwrap(),
                MetaFieldDecl::Whole(ok_whole.to_owned())
            );
        }
        assert_eq!(
            parse_and_validate_meta_field_decl("type 'draft'", "provenance.agent_confidence")
                .unwrap(),
            MetaFieldDecl::SubKey {
                field: "provenance".to_owned(),
                subkeys: vec!["agent_confidence".to_owned()],
            }
        );
        for bad in [
            "custom_checks[].score",
            "sources[ ].verified",
            "metadata. _schema-version",
        ] {
            let err = parse_and_validate_meta_field_decl("type 'draft'", bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "bad={bad}");
            assert!(err.message.contains("meta_fields"), "{}", err.message);
        }
    }
}
