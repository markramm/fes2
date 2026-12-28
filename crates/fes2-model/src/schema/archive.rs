//! External archive roots declared in `kb.yaml` or `.fes2-library.toml`: a path, a layout kind
//! and whether it is read-only, with the checks a declaration must pass.

use crate::error::{ErrorCode, FesError};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Layout kind for a configured external archive root (ADR-0008 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRootKind {
    /// Content-addressed directory layout (`<root>/<sha256>` or `<root>/<2-hex>/<sha256>`).
    #[default]
    CasSha256,
    /// Proviso flat human-named archive indexed by `MANIFEST-proviso.txt`
    /// (with legacy `MANIFEST-evidence-search.txt` fallback).
    ProvisoManifest,
}

impl ArchiveRootKind {
    /// Returns lowercase wire/config identifier for this archive root kind.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CasSha256 => "cas_sha256",
            Self::ProvisoManifest => "proviso_manifest",
        }
    }
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// Declarative external archive root configuration shared by `kb.yaml` and `.fes2-library.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveRootSpec {
    pub path: String,
    #[serde(default)]
    pub kind: ArchiveRootKind,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub read_only: bool,
}

/// Validates declared external archive roots in `kb.yaml` or `.fes2-library.toml`.
pub fn validate_archive_roots(
    archives: &BTreeMap<String, ArchiveRootSpec>,
) -> Result<(), FesError> {
    for (name, spec) in archives {
        crate::validate_safe_name("archive root name", name)?;
        let trimmed = spec.path.trim();
        if trimmed.is_empty()
            || trimmed.contains('\0')
            || trimmed.contains('\n')
            || trimmed.contains('\r')
        {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!("archive root '{name}' path must be a non-empty single-line path"),
            ));
        }
        if matches!(spec.kind, ArchiveRootKind::ProvisoManifest) && !spec.read_only {
            return Err(FesError::new(
                ErrorCode::SchemaMismatch,
                format!(
                    "archive root '{name}' with kind 'proviso_manifest' is strictly read-only (set read_only: true or omit)"
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{validate_archive_roots, ArchiveRootKind, ArchiveRootSpec};
    use crate::{ErrorCode, KbSchema};
    use std::collections::BTreeMap;

    #[test]
    fn parses_archive_roots_in_kb_yaml() {
        let yaml = concat!(
            "version: 2\n",
            "name: archive-test\n",
            "archives:\n",
            "  proviso:\n",
            "    path: \"$PROVISO_ARCHIVE\"\n",
            "    kind: proviso_manifest\n",
            "  cas:\n",
            "    path: \"./cas-root\"\n",
            "    kind: cas_sha256\n",
            "types:\n",
            "  note:\n",
            "    fields: {}\n",
        );
        let schema = KbSchema::parse_yaml(yaml).unwrap();
        assert_eq!(schema.archives.len(), 2);
        assert_eq!(
            schema.archives["proviso"].kind,
            ArchiveRootKind::ProvisoManifest
        );
        assert!(schema.archives["proviso"].read_only);
        assert_eq!(schema.archives["cas"].kind, ArchiveRootKind::CasSha256);
    }

    #[test]
    fn rejects_writable_proviso_manifest_and_empty_paths() {
        let mut bad = BTreeMap::new();
        bad.insert(
            "proviso".to_owned(),
            ArchiveRootSpec {
                path: "/tmp/archive".to_owned(),
                kind: ArchiveRootKind::ProvisoManifest,
                read_only: false,
            },
        );
        let err = validate_archive_roots(&bad).unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);

        let mut empty = BTreeMap::new();
        empty.insert(
            "cas".to_owned(),
            ArchiveRootSpec {
                path: "   ".to_owned(),
                kind: ArchiveRootKind::CasSha256,
                read_only: true,
            },
        );
        let err2 = validate_archive_roots(&empty).unwrap_err();
        assert_eq!(err2.code, ErrorCode::SchemaMismatch);
    }
}
