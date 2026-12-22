//! Optional top-level `search:` configuration in `kb.yaml`.
//!
//! ```yaml
//! search:
//!   semantic:
//!     min_score: 0.30
//! ```
//!
//! Stored in `KbSchema.extra` (so serialization round-trips byte-for-byte); this module recognizes
//! the key (no `unknown_schema_key` lint warning), validates `search.semantic.min_score` against
//! the valid cosine range `[-1.0, 1.0]`, and exposes a typed read-only view.

use crate::error::{ErrorCode, FesError};
use crate::schema::KbSchema;
use serde_json::Value;

/// Minimum allowed cosine similarity cutoff.
pub const MIN_SEMANTIC_CUTOFF: f64 = -1.0;
/// Maximum allowed cosine similarity cutoff.
pub const MAX_SEMANTIC_CUTOFF: f64 = 1.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SemanticSearchConfig {
    pub min_score: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchConfig {
    pub semantic: Option<SemanticSearchConfig>,
}

/// Validates that `value` is a finite cosine similarity score in `[-1.0, 1.0]`.
pub fn validate_semantic_min_score(
    value: f64,
    code: ErrorCode,
    source: &str,
) -> Result<f64, FesError> {
    if !value.is_finite() || !(MIN_SEMANTIC_CUTOFF..=MAX_SEMANTIC_CUTOFF).contains(&value) {
        return Err(FesError::new(
            code,
            format!(
                "{source} must be a finite cosine score between {MIN_SEMANTIC_CUTOFF} and {MAX_SEMANTIC_CUTOFF}, got {value}"
            ),
        ));
    }
    Ok(value)
}

impl KbSchema {
    /// Parses and validates the optional top-level `search:` mapping. `Ok(None)` when absent.
    pub fn search_config(&self) -> Result<Option<SearchConfig>, FesError> {
        let Some(raw) = self.extra.get("search") else {
            return Ok(None);
        };
        if raw.is_null() {
            return Ok(None);
        }
        let Some(map) = raw.as_object() else {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                "kb.yaml 'search' must be a mapping (e.g. search: { semantic: { min_score: 0.30 } })",
            ));
        };
        let semantic = match map.get("semantic") {
            None | Some(Value::Null) => None,
            Some(Value::Object(sem_map)) => {
                let min_score = match sem_map.get("min_score") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let n = v.as_f64().ok_or_else(|| {
                            FesError::new(
                                ErrorCode::SchemaMismatch,
                                "kb.yaml 'search.semantic.min_score' must be a number between -1.0 and 1.0",
                            )
                        })?;
                        Some(validate_semantic_min_score(
                            n,
                            ErrorCode::SchemaMismatch,
                            "kb.yaml 'search.semantic.min_score'",
                        )?)
                    }
                };
                Some(SemanticSearchConfig { min_score })
            }
            Some(_) => {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    "kb.yaml 'search.semantic' must be a mapping (e.g. semantic: { min_score: 0.30 })",
                ));
            }
        };
        Ok(Some(SearchConfig { semantic }))
    }

    /// Returns the configured per-KB semantic cosine cutoff (`search.semantic.min_score`), if set.
    pub fn semantic_min_score(&self) -> Option<f64> {
        self.search_config()
            .ok()
            .flatten()
            .and_then(|s| s.semantic)
            .and_then(|sem| sem.min_score)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_search_semantic_min_score_and_recognizes_top_level_key() {
        let yaml = "version: 2\nname: test\nsearch:\n  semantic:\n    min_score: 0.25\ntypes: {}\n";
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        assert_eq!(schema.semantic_min_score(), Some(0.25));
        assert!(schema.unknown_top_level_keys().is_empty());
    }

    #[test]
    fn rejects_out_of_range_or_malformed_search_semantic_min_score() {
        for bad in [
            "version: 2\nname: t\nsearch:\n  semantic:\n    min_score: 1.5\ntypes: {}\n",
            "version: 2\nname: t\nsearch:\n  semantic:\n    min_score: -1.1\ntypes: {}\n",
            "version: 2\nname: t\nsearch:\n  semantic:\n    min_score: high\ntypes: {}\n",
            "version: 2\nname: t\nsearch: 123\ntypes: {}\n",
            "version: 2\nname: t\nsearch:\n  semantic: 123\ntypes: {}\n",
        ] {
            let err = KbSchema::parse_yaml(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "{bad}: {err:?}");
        }
    }
}
