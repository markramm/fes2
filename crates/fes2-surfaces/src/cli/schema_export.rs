//! `fes schema export`: print a JSON description of the interface: operation names, HTTP RPC
//! operations, server-sent event names, error codes and the error envelope.
//!
//! It reads no KB and needs no daemon, and one build always prints the same document.

use crate::cli::meta_args::OutputFormat;
use fes2_model::{
    ErrorCode, Request, HTTP_API_VERSION, KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
};
use serde_json::{json, Value};

/// Contract schema version for the `fes schema export` envelope itself.
pub(crate) const SCHEMA_EXPORT_VERSION: u32 = 1;

/// Exhaustive, sorted list of SSE event names emitted by `fes serve` (`/api/v2/events`).
pub(crate) const SSE_EVENTS: &[&str] = &[
    "artifact.attached",
    "artifact.ingested",
    "artifact.layer_attached",
    "asset.uploaded",
    "commit.created",
    "entry.created",
    "entry.deleted",
    "entry.moved",
    "entry.patched",
    "fs.synced",
    "lease.changed",
    "meta.appended",
    "meta.resolved",
];

/// Exhaustive list of canonical `ErrorCode` wire names (matching `SCREAMING_SNAKE_CASE` JSON).
fn all_error_codes() -> Vec<&'static str> {
    let mut codes = vec![
        ErrorCode::NotFound.as_str(),
        ErrorCode::Ambiguous.as_str(),
        ErrorCode::DuplicateId.as_str(),
        ErrorCode::ValidationFailed.as_str(),
        ErrorCode::TransitionDenied.as_str(),
        ErrorCode::Conflict.as_str(),
        ErrorCode::TruncatedReadWriteRefused.as_str(),
        ErrorCode::MetaItemUnmatched.as_str(),
        ErrorCode::UnsafeYamlConstruct.as_str(),
        ErrorCode::SchemaMismatch.as_str(),
        ErrorCode::LibraryTrustViolation.as_str(),
        ErrorCode::OutsideKbRoot.as_str(),
        ErrorCode::KbNotFound.as_str(),
        ErrorCode::ProtocolNotBound.as_str(),
        ErrorCode::LeaseHeld.as_str(),
        ErrorCode::PermissionDenied.as_str(),
        ErrorCode::InvalidArgument.as_str(),
        ErrorCode::IoError.as_str(),
        ErrorCode::IndexError.as_str(),
    ];
    codes.sort_unstable();
    codes
}

fn sorted_static_list(items: &[&'static str]) -> Vec<&'static str> {
    let mut out = items.to_vec();
    out.sort_unstable();
    out
}

/// Builds the deterministic JSON contract document for `fes schema export`.
pub(crate) fn build_schema_export_json() -> Value {
    let ops = sorted_static_list(Request::ALL_OP_NAMES);
    let http_rpc_ops = sorted_static_list(Request::HTTP_RPC_OP_NAMES);
    let sse_events = sorted_static_list(SSE_EVENTS);
    let error_codes = all_error_codes();

    json!({
        "schema_version": SCHEMA_EXPORT_VERSION,
        "fes_version": env!("CARGO_PKG_VERSION"),
        "api_version": HTTP_API_VERSION,
        "kb_schema_version_min": KB_SCHEMA_VERSION_MIN,
        "kb_schema_version_max": KB_SCHEMA_VERSION_MAX,
        "error_envelope": {
            "ok": false,
            "error": {
                "code": "SCREAMING_SNAKE_CASE",
                "message": "string",
                "retryable": false,
                "suggestion": "string?",
                "did_you_mean": ["string"],
                "candidate_kbs": ["string"],
                "candidate_paths": ["string"],
                "violations": [],
                "current_hash": "string?",
                "current_body_hash": "string?",
                "current_frontmatter_hash": "string?",
                "left_behind": ["string"],
            },
            "codes": error_codes,
        },
        "ops": ops,
        "http_rpc_ops": http_rpc_ops,
        "sse_events": sse_events,
    })
}

/// Executes `fes schema export` completely offline (no daemon, KB, or cache dir required).
pub(crate) fn run_schema_export_command(format: OutputFormat) -> i32 {
    let doc = build_schema_export_json();
    let rendered = match format {
        OutputFormat::Jsonl => serde_json::to_string(&doc),
        OutputFormat::Json
        | OutputFormat::Text
        | OutputFormat::Agent
        | OutputFormat::Ids
        | OutputFormat::Yaml
        | OutputFormat::Markdown => serde_json::to_string_pretty(&doc),
    };
    match rendered {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(err) => {
            eprintln!("error: failed to serialize schema export: {err}");
            3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_export_is_deterministic_and_complete() {
        let a = build_schema_export_json();
        let b = build_schema_export_json();
        assert_eq!(a, b);
        assert_eq!(
            serde_json::to_string_pretty(&a).unwrap(),
            serde_json::to_string_pretty(&b).unwrap()
        );
        assert_eq!(a["schema_version"], 1);
        assert_eq!(a["fes_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(a["api_version"], "v2");
        assert!(a["error_envelope"]["codes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "LEASE_HELD"));
        let ops = a["ops"].as_array().unwrap();
        assert!(!ops.is_empty());
        assert!(ops.iter().any(|v| v == "query"));
        assert!(ops.iter().any(|v| v == "queue_claim"));
        let sse = a["sse_events"].as_array().unwrap();
        assert!(sse.iter().any(|v| v == "entry.created"));
        assert!(sse.iter().any(|v| v == "lease.changed"));
        assert!(sse.iter().any(|v| v == "meta.appended"));
    }

    #[test]
    fn schema_export_keys_lists_sorted_and_http_ops_subset() {
        let doc = build_schema_export_json();
        let obj = doc.as_object().unwrap();

        for key in [
            "schema_version",
            "fes_version",
            "api_version",
            "kb_schema_version_min",
            "kb_schema_version_max",
            "error_envelope",
            "ops",
            "http_rpc_ops",
            "sse_events",
        ] {
            assert!(obj.contains_key(key), "missing top-level key: {key}");
        }

        let min_v = doc["kb_schema_version_min"].as_u64().unwrap();
        let max_v = doc["kb_schema_version_max"].as_u64().unwrap();
        assert!(min_v <= max_v);

        fn assert_sorted_unique<'a>(arr: &'a [Value], label: &str) -> Vec<&'a str> {
            let strs: Vec<&'a str> = arr.iter().map(|v| v.as_str().unwrap()).collect();
            assert!(!strs.is_empty(), "{label} must not be empty");
            for w in strs.windows(2) {
                assert!(
                    w[0] < w[1],
                    "{label} not strictly sorted/unique: {:?} >= {:?}",
                    w[0],
                    w[1]
                );
            }
            strs
        }

        let ops = assert_sorted_unique(doc["ops"].as_array().unwrap(), "ops");
        let http_rpc_ops =
            assert_sorted_unique(doc["http_rpc_ops"].as_array().unwrap(), "http_rpc_ops");
        let _sse = assert_sorted_unique(doc["sse_events"].as_array().unwrap(), "sse_events");
        let _codes = assert_sorted_unique(
            doc["error_envelope"]["codes"].as_array().unwrap(),
            "error_envelope.codes",
        );

        for op in &http_rpc_ops {
            assert!(
                ops.contains(op),
                "http_rpc_ops entry {op:?} missing from ops"
            );
        }

        assert_eq!(doc["error_envelope"]["ok"], false);
        let err_obj = doc["error_envelope"]["error"].as_object().unwrap();
        for field in ["code", "message", "retryable", "suggestion", "current_hash"] {
            assert!(err_obj.contains_key(field), "missing error field: {field}");
        }
    }
}
