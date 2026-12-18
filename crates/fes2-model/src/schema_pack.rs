//! Optional top-level `pack:` metadata mapping in `kb.yaml` (reference-pack provenance).
//!
//! A reference pack (e.g. a vendored docs KB) declares what it covers and how fresh it is:
//!
//! ```yaml
//! pack:
//!   name: seam-reference
//!   version: 1.4.0
//!   covers_version: "2.1"
//!   freshness_days: 90
//! ```
//!
//! The mapping stays in `KbSchema.extra` (so serialization round-trips byte-for-byte); this module
//! only recognizes the key (no `unknown_schema_key` lint warning), validates the shape of the
//! well-known sub-keys, and exposes a typed read-only view. Unknown sub-keys are preserved.

use crate::error::{ErrorCode, FesError};
use crate::schema::KbSchema;
use serde_yaml::Value;
use std::collections::BTreeMap;

/// Typed read-only view of the `pack:` mapping. Scalars are normalized to strings so that
/// `version: 1.4` and `version: "1.4"` read the same.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PackMetadata {
    pub name: Option<String>,
    pub version: Option<String>,
    pub covers_version: Option<String>,
    pub freshness_days: Option<u32>,
    /// Any additional sub-keys, preserved untouched.
    pub extra: BTreeMap<String, Value>,
}

fn scalar_text(key: &str, value: &Value) -> Result<String, FesError> {
    let text = match value {
        Value::String(s) => Some(s.trim().to_owned()).filter(|t| !t.is_empty()),
        Value::Number(n) => Some(n.to_string()),
        Value::Null
        | Value::Bool(_)
        | Value::Sequence(_)
        | Value::Mapping(_)
        | Value::Tagged(_) => None,
    };
    text.ok_or_else(|| {
        FesError::new(
            ErrorCode::SchemaMismatch,
            format!("kb.yaml 'pack.{key}' must be a non-empty string or number"),
        )
    })
}

fn freshness_days(value: &Value) -> Result<u32, FesError> {
    value
        .as_u64()
        .filter(|d| *d > 0)
        .and_then(|d| u32::try_from(d).ok())
        .ok_or_else(|| {
            FesError::new(
                ErrorCode::SchemaMismatch,
                "kb.yaml 'pack.freshness_days' must be a positive integer",
            )
        })
}

impl KbSchema {
    /// Parses the optional top-level `pack:` mapping. `Ok(None)` when absent.
    pub fn pack(&self) -> Result<Option<PackMetadata>, FesError> {
        let Some(raw) = self.extra.get("pack") else {
            return Ok(None);
        };
        let Some(map) = raw.as_mapping() else {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                "kb.yaml 'pack' must be a mapping (e.g. pack: { name, version, covers_version, freshness_days })",
            ));
        };
        let mut meta = PackMetadata::default();
        for (k, v) in map {
            let Some(key) = k.as_str() else {
                return Err(FesError::new(
                    ErrorCode::SchemaMismatch,
                    "kb.yaml 'pack' keys must be strings",
                ));
            };
            match key {
                "name" => meta.name = Some(scalar_text(key, v)?),
                "version" => meta.version = Some(scalar_text(key, v)?),
                "covers_version" => meta.covers_version = Some(scalar_text(key, v)?),
                "freshness_days" => meta.freshness_days = Some(freshness_days(v)?),
                other => {
                    meta.extra.insert(other.to_owned(), v.clone());
                }
            }
        }
        Ok(Some(meta))
    }
}

#[cfg(test)]
mod tests {
    use crate::{ErrorCode, KbSchema};

    fn parse(pack_yaml: &str) -> Result<KbSchema, crate::FesError> {
        KbSchema::parse_yaml(&format!(
            "version: 2\nname: ref\n{pack_yaml}types:\n  note:\n    fields: {{}}\n"
        ))
    }

    #[test]
    fn pack_is_recognized_typed_and_round_trips() {
        let yaml = "pack:\n  name: seam-reference\n  version: 1.4\n  covers_version: \"2.1\"\n  freshness_days: 90\n  maintainer: docs-team\n";
        let schema = parse(yaml).unwrap();
        assert!(schema.unknown_top_level_keys().is_empty());
        let pack = schema.pack().unwrap().unwrap();
        assert_eq!(pack.name.as_deref(), Some("seam-reference"));
        assert_eq!(pack.version.as_deref(), Some("1.4"));
        assert_eq!(pack.covers_version.as_deref(), Some("2.1"));
        assert_eq!(pack.freshness_days, Some(90));
        assert!(pack.extra.contains_key("maintainer"));
        let back = serde_yaml::to_string(&schema).unwrap();
        assert!(back.contains("pack:") && back.contains("maintainer"));
    }

    #[test]
    fn absent_pack_is_none_and_other_unknown_keys_still_warn() {
        let schema = parse("").unwrap();
        assert_eq!(schema.pack().unwrap(), None);
        let schema = parse("pack: { name: p }\nmystery: 1\n").unwrap();
        assert_eq!(schema.unknown_top_level_keys(), vec!["mystery"]);
    }

    #[test]
    fn malformed_pack_is_rejected_with_schema_mismatch() {
        for bad in [
            "pack: just-a-string\n",
            "pack: [a, b]\n",
            "pack: { freshness_days: 0 }\n",
            "pack: { freshness_days: soon }\n",
            "pack: { name: [x] }\n",
            "pack: { covers_version: \"\" }\n",
        ] {
            let err = parse(bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::SchemaMismatch, "{bad}: {err:?}");
            assert!(err.message.contains("pack"), "{bad}: {}", err.message);
        }
    }
}
