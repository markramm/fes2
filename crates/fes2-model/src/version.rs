//! Canonical API, MCP, `kb.yaml`, and SQLite index schema version constants and diagnostics.

use crate::error::{ErrorCode, FesError};
use serde::Deserialize;

/// Active HTTP REST/SSE API major version prefix segment (`/api/v2`).
pub const HTTP_API_VERSION: &str = "v2";

/// Supported HTTP API major versions served by this binary.
pub const SUPPORTED_HTTP_API_VERSIONS: &[&str] = &["v2"];

/// Canonical HTTP response header advertising the served API major version.
pub const HTTP_API_VERSION_HEADER: &str = "X-Fes2-Api-Version";

/// Standard deprecation response headers used when deprecating routes or fields.
pub const DEPRECATION_HEADERS: &[&str] = &["Deprecation", "Sunset", "Link"];

/// MCP JSON-RPC protocol revision announced by `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

/// Static 15-tool MCP contract version (`ADR-0003`).
pub const MCP_TOOL_CONTRACT_VERSION: &str = "1";

/// Fixed static MCP tool count enforced by `ADR-0003`.
pub const MCP_STATIC_TOOL_COUNT: usize = 15;

/// Minimum `kb.yaml` schema version recognized by migration tooling (`v1`).
pub const KB_SCHEMA_VERSION_MIN: u32 = 1;

/// Maximum active `kb.yaml` schema version supported by this binary (`v2`).
pub const KB_SCHEMA_VERSION_MAX: u32 = 2;

/// Derived SQLite index `PRAGMA user_version` without R-Tree support.
pub const INDEX_SCHEMA_VERSION_BASE: i64 = 300;

/// Derived SQLite index `PRAGMA user_version` with R-Tree spatial index support.
pub const INDEX_SCHEMA_VERSION: i64 = 301;

/// Shared SQLite WAL lease DB (`leases.db`) `PRAGMA user_version`.
pub const LEASE_SCHEMA_VERSION: i64 = 1;

#[derive(Deserialize)]
struct KbYamlVersionProbe {
    #[serde(default)]
    version: Option<u32>,
    #[serde(default)]
    schema_version: Option<u32>,
}

/// Pre-checks raw `kb.yaml` text for an unsupported future `version` or `schema_version`
/// before full deserialization so future schema changes still yield an actionable diagnostic.
pub fn check_raw_kb_yaml_version(raw: &str) -> Result<(), FesError> {
    let Ok(probe) = serde_yaml::from_str::<KbYamlVersionProbe>(raw) else {
        return Ok(());
    };
    if let Some(ver) = probe.schema_version {
        if ver > KB_SCHEMA_VERSION_MAX {
            return Err(future_kb_schema_version_error(ver));
        }
    }
    if let Some(ver) = probe.version {
        if ver > KB_SCHEMA_VERSION_MAX {
            return Err(future_kb_schema_version_error(ver));
        }
    }
    Ok(())
}

/// Validates a parsed `kb.yaml` schema version against `KB_SCHEMA_VERSION_MIN..=KB_SCHEMA_VERSION_MAX`.
pub fn validate_kb_schema_version(ver: u32) -> Result<(), FesError> {
    if ver > KB_SCHEMA_VERSION_MAX {
        return Err(future_kb_schema_version_error(ver));
    }
    if ver != KB_SCHEMA_VERSION_MAX {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "unsupported kb.yaml schema version {ver}; expected version: {KB_SCHEMA_VERSION_MAX} \
                 (supported range {KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX}, current fes2 binary version {})",
                env!("CARGO_PKG_VERSION")
            ),
        )
        .with_suggestion("Run 'fes2 migrate' or set 'version: 2' in kb.yaml."));
    }
    Ok(())
}

fn future_kb_schema_version_error(ver: u32) -> FesError {
    FesError::new(
        ErrorCode::SchemaMismatch,
        format!(
            "unsupported future kb.yaml schema version {ver}; supported range is \
             {KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX} (current fes2 binary version {})",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .with_suggestion(format!(
        "Upgrade fes2 or downgrade schema_version (version) in kb.yaml to {KB_SCHEMA_VERSION_MAX}."
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        check_raw_kb_yaml_version, validate_kb_schema_version, KB_SCHEMA_VERSION_MAX,
        KB_SCHEMA_VERSION_MIN,
    };
    use crate::ErrorCode;

    #[test]
    fn rejects_future_schema_version_with_actionable_upgrade_hint() {
        let err = check_raw_kb_yaml_version("schema_version: 99\nname: future\n").unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("99"));
        assert!(err.message.contains(&format!(
            "{KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX}"
        )));
        assert!(err.message.contains(env!("CARGO_PKG_VERSION")));
        assert!(err
            .suggestion()
            .unwrap_or("")
            .contains("Upgrade fes2 or downgrade schema_version"));

        let err_v = validate_kb_schema_version(42).unwrap_err();
        assert_eq!(err_v.code, ErrorCode::SchemaMismatch);
        assert!(err_v.message.contains("42"));
    }
}
