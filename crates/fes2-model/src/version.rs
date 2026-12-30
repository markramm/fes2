//! Version numbers for the HTTP API, MCP, `kb.yaml`, the meta record format and the SQLite
//! index, and the check that refuses a `kb.yaml` whose `version` this binary does not support.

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

/// MCP protocol versions `initialize` can agree on, oldest first. `2025-03-26` introduced
/// Streamable HTTP. `2026-07-28` is absent because it replaces `initialize`.
pub const MCP_PROTOCOL_VERSIONS: &[&str] = &[
    "2024-11-05",
    "2025-03-26",
    "2025-06-18",
    MCP_PROTOCOL_VERSION,
];

/// Newest supported MCP protocol version, offered to a client that asks for an unknown one.
pub const MCP_PROTOCOL_VERSION: &str = "2025-11-25";

/// Version of the fixed 15-tool MCP contract. See ADR-0003.
pub const MCP_TOOL_CONTRACT_VERSION: &str = "2";

/// Number of MCP tools; the set is fixed. See ADR-0003.
pub const MCP_STATIC_TOOL_COUNT: usize = 15;

/// Minimum `kb.yaml` format version supported by this binary (`v1`).
pub const KB_SCHEMA_VERSION_MIN: u32 = 1;

/// Maximum `kb.yaml` format version supported by this binary (`v2`).
pub const KB_SCHEMA_VERSION_MAX: u32 = 2;

/// Current `.kb/meta/` record format version understood by this binary. See ADR-0055.
pub const CURRENT_META_FORMAT_VERSION: u32 = 1;

/// Derived SQLite index `PRAGMA user_version` without R-Tree support.
pub const INDEX_SCHEMA_VERSION_BASE: i64 = 306;

/// Derived SQLite index `PRAGMA user_version` with R-Tree spatial index support.
pub const INDEX_SCHEMA_VERSION: i64 = 307;

/// Shared SQLite WAL lease DB (`leases.db`) `PRAGMA user_version`.
pub const LEASE_SCHEMA_VERSION: i64 = 2;

#[derive(Deserialize)]
struct KbYamlVersionProbe {
    #[serde(default)]
    version: Option<serde_json::Value>,
}

/// Pre-checks raw `kb.yaml` text for an unsupported `version` before full deserialization so
/// future schema changes still yield an actionable diagnostic.
///
/// `schema_version` is deliberately NOT checked here: in Format 1 it is the KB author's own
/// revision counter, not the file format version.
pub fn check_raw_kb_yaml_version(raw: &str) -> Result<(), FesError> {
    let Ok(probe) = crate::yaml::from_str::<KbYamlVersionProbe>(raw) else {
        return Ok(());
    };
    let Some(val) = probe.version else {
        return Ok(());
    };
    validate_raw_version_value(&val)
}

fn validate_raw_version_value(val: &serde_json::Value) -> Result<(), FesError> {
    match val {
        serde_json::Value::Null => Ok(()),
        serde_json::Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                match u32::try_from(u) {
                    Ok(v) => validate_kb_schema_version(v),
                    Err(_) => Err(future_kb_schema_version_error(u32::MAX)),
                }
            } else {
                Err(invalid_kb_schema_version_value_error(&n.to_string()))
            }
        }
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if let Ok(parsed) = trimmed.parse::<u32>() {
                validate_kb_schema_version(parsed)?;
            }
            Err(invalid_kb_schema_version_value_error(&format!(
                "\"{trimmed}\""
            )))
        }
        serde_json::Value::Bool(_) | serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
            Err(invalid_kb_schema_version_value_error("non-integer value"))
        }
    }
}

fn invalid_kb_schema_version_value_error(found: &str) -> FesError {
    FesError::new(
        ErrorCode::SchemaMismatch,
        format!(
            "unsupported kb.yaml version {found}; expected an integer in \
             {KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX} (current fes2 binary version {})",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .with_suggestion(format!(
        "Set integer 'version: {KB_SCHEMA_VERSION_MIN}' or 'version: {KB_SCHEMA_VERSION_MAX}' (or omit 'version:' for Format 1) in kb.yaml."
    ))
}

/// Validates a parsed `kb.yaml` format version against `KB_SCHEMA_VERSION_MIN..=KB_SCHEMA_VERSION_MAX`.
pub fn validate_kb_schema_version(ver: u32) -> Result<(), FesError> {
    if ver > KB_SCHEMA_VERSION_MAX {
        return Err(future_kb_schema_version_error(ver));
    }
    if ver < KB_SCHEMA_VERSION_MIN {
        return Err(FesError::new(
            ErrorCode::SchemaMismatch,
            format!(
                "unsupported kb.yaml version {ver}; supported range is \
                 {KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX} (current fes2 binary version {})",
                env!("CARGO_PKG_VERSION")
            ),
        )
        .with_suggestion(format!(
            "Set 'version: {KB_SCHEMA_VERSION_MIN}' or 'version: {KB_SCHEMA_VERSION_MAX}' (or omit 'version:' for Format 1) in kb.yaml."
        )));
    }
    Ok(())
}

fn future_kb_schema_version_error(ver: u32) -> FesError {
    FesError::new(
        ErrorCode::SchemaMismatch,
        format!(
            "unsupported future kb.yaml version {ver}; max supported version is {KB_SCHEMA_VERSION_MAX} \
             (supported range {KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX}, current fes2 binary version {})",
            env!("CARGO_PKG_VERSION")
        ),
    )
    .with_suggestion(format!(
        "Upgrade fes2 or downgrade version in kb.yaml to {KB_SCHEMA_VERSION_MAX}."
    ))
}

#[cfg(test)]
mod tests {
    use super::{
        check_raw_kb_yaml_version, validate_kb_schema_version, CURRENT_META_FORMAT_VERSION,
        KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
    };
    use crate::ErrorCode;

    #[test]
    fn rejects_future_and_zero_version_while_ignoring_schema_version_counter() {
        assert_eq!(CURRENT_META_FORMAT_VERSION, 1);
        // Format-1 `schema_version` is the author's revision counter and must never be rejected.
        assert!(check_raw_kb_yaml_version("schema_version: 99\nname: author-rev\n").is_ok());
        assert!(check_raw_kb_yaml_version("name: implicit-v1\n").is_ok());
        assert!(check_raw_kb_yaml_version("version: 1\nname: v1\n").is_ok());
        assert!(check_raw_kb_yaml_version("version: 2\nname: v2\n").is_ok());

        let err = check_raw_kb_yaml_version("version: 99\nname: future\n").unwrap_err();
        assert_eq!(err.code, ErrorCode::SchemaMismatch);
        assert!(err.message.contains("99"));
        assert!(err.message.contains(&format!(
            "{KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX}"
        )));
        assert!(err.message.contains(env!("CARGO_PKG_VERSION")));
        assert!(err
            .suggestion()
            .unwrap_or("")
            .contains("Upgrade fes2 or downgrade version"));

        let err_zero = validate_kb_schema_version(0).unwrap_err();
        assert_eq!(err_zero.code, ErrorCode::SchemaMismatch);
        assert!(err_zero.message.contains('0'));

        let err_v = validate_kb_schema_version(42).unwrap_err();
        assert_eq!(err_v.code, ErrorCode::SchemaMismatch);
        assert!(err_v.message.contains("42"));

        let err_str = check_raw_kb_yaml_version("version: \"3\"\nname: bad\n").unwrap_err();
        assert_eq!(err_str.code, ErrorCode::SchemaMismatch);
        assert!(err_str.message.contains("3"));
        assert!(err_str.message.contains(&format!(
            "{KB_SCHEMA_VERSION_MIN}..={KB_SCHEMA_VERSION_MAX}"
        )));

        let err_alpha = check_raw_kb_yaml_version("version: \"abc\"\nname: bad\n").unwrap_err();
        assert_eq!(err_alpha.code, ErrorCode::SchemaMismatch);
        assert!(err_alpha.message.contains("\"abc\""));

        let err_float = check_raw_kb_yaml_version("version: 3.0\nname: bad\n").unwrap_err();
        assert_eq!(err_float.code, ErrorCode::SchemaMismatch);
        assert!(err_float.message.contains("3.0"));
    }
}
