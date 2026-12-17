//! `kb.yaml` `meta_fields` declaration parser, canonical key folding, never-meta list,
//! and closed split-list validation (ADR-0055).

use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Fields that may NEVER be declared whole in `meta_fields` (ADR-0055).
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
    "lifecycle",
    "_schema_version",
];

/// Closed split-list sub-keys permitted on `sources[]` (citations stay in frontmatter).
pub const SOURCES_CLOSED_SPLIT_KEYS: &[&str] =
    &["verified", "verified_by", "archive_url", "confidence"];

/// Closed split-list sub-keys permitted on `claims[]` (assertions stay in frontmatter).
pub const CLAIMS_CLOSED_SPLIT_KEYS: &[&str] =
    &["outcome", "checked", "read", "found_by", "verified_by"];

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

/// Returns `true` when canonical key `field` is on the ADR-0055 never-meta list.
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
        let stripped = s.strip_prefix("metadata.").map(str::trim_start);
        match stripped {
            Some(rest) if !rest.is_empty() => s = rest.to_owned(),
            _ => break,
        }
    }
    if matches!(
        s.as_str(),
        "_schema-version" | "schema_version" | "schema-version"
    ) && (raw.trim().starts_with('_')
        || raw
            .trim()
            .to_ascii_lowercase()
            .ends_with("._schema-version"))
    {
        return "_schema_version".to_owned();
    }
    s
}

/// Parses and validates a single `meta_fields` declaration string against ADR-0055 rules
/// (canonical key folding, never-meta refusal, and closed split-lists).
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
                "{scope}: field '{field}' (from '{raw}') is on the never-meta list and cannot be moved as a whole field"
            ),
        ));
    }
    Ok(MetaFieldDecl::Whole(field))
}

fn split_list_item_syntax(raw: &str) -> Option<(&str, &str)> {
    let open = raw.find('[')?;
    let after_open = &raw[open + 1..];
    let close_rel = after_open.find(']')?;
    let inside = after_open[..close_rel].trim();
    if !inside.is_empty() {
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
    if NEVER_META_FIELDS.contains(&field.as_str()) {
        let allowed = closed_split_keys_for_field(&field);
        if allowed.is_empty() {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{scope}: never-meta field '{field}' permits no sub-key splits (refused '{raw}')"
                ),
            ));
        }
        if !allowed.contains(&subkey.as_str()) {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "{scope}: sub-key '{subkey}' is not in the closed split-list for never-meta field '{field}' (allowed: {})",
                    allowed.join(", ")
                ),
            ));
        }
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
                    "{scope}: never-meta field '{field}' permits no sub-key splits (refused '{raw}')"
                ),
            ));
        }
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "{scope}: never-meta list field '{field}' requires list-item syntax '{field}[].<subkey>' (allowed: {})",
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

/// Validates a list of raw `meta_fields` declarations and returns deduplicated parsed declarations.
pub fn parse_and_validate_meta_field_list(
    scope: &str,
    raw_list: &[String],
) -> Result<Vec<MetaFieldDecl>, FesError> {
    let mut out = Vec::with_capacity(raw_list.len());
    let mut seen = BTreeSet::new();
    for raw in raw_list {
        let decl = parse_and_validate_meta_field_decl(scope, raw)?;
        if seen.insert(decl.clone()) {
            out.push(decl);
        }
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
    fn allows_non_never_meta_whole_subkey_and_list_subkey() {
        assert_eq!(
            parse_and_validate_meta_field_decl("type 'draft'", "revision_log").unwrap(),
            MetaFieldDecl::Whole("revision_log".to_owned())
        );
        assert_eq!(
            parse_and_validate_meta_field_decl("type 'draft'", "provenance.agent_confidence")
                .unwrap(),
            MetaFieldDecl::SubKey {
                field: "provenance".to_owned(),
                subkeys: vec!["agent_confidence".to_owned()],
            }
        );
        assert_eq!(
            parse_and_validate_meta_field_decl("type 'draft'", "custom_checks[].score").unwrap(),
            MetaFieldDecl::ListItemSubKey {
                field: "custom_checks".to_owned(),
                subkey: "score".to_owned(),
            }
        );
    }
}
