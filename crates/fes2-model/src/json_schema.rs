//! JSON Schema generation for the FeS2 HTTP API v2 wire contracts.
//!
//! Produces a self-contained JSON Schema (Draft 2020-12) bundle describing
//! `Request`, `Outcome`, `FesError`, `PatchOp`, and `RpcEnvelope` so external
//! TypeScript, Swift, Python, and IDE clients can generate typed bindings.

use crate::authz::{RetentionPolicy, StorageKind};
use crate::error::FesError;
use crate::outcome::Outcome;
use crate::queue::{QueueItem, RpcEnvelope};
use crate::queue_workflows::QueueParkedItem;
use crate::request::{PatchOp, Request};
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde_json::Value;
use std::borrow::Cow;
use std::sync::OnceLock;

impl JsonSchema for StorageKind {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("StorageKind")
    }

    fn json_schema(_gen: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "enum": ["markdown_dir", "sqlite", "log_stream"]
        })
    }
}

impl JsonSchema for RetentionPolicy {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("RetentionPolicy")
    }

    fn json_schema(_gen: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "oneOf": [
                {
                    "type": "string",
                    "const": "permanent"
                },
                {
                    "type": "object",
                    "properties": {
                        "ttl_days": {
                            "type": "integer",
                            "format": "uint32",
                            "minimum": 0
                        }
                    },
                    "required": ["ttl_days"],
                    "additionalProperties": false
                }
            ]
        })
    }
}

impl JsonSchema for QueueParkedItem {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("QueueParkedItem")
    }

    fn json_schema(gen: &mut SchemaGenerator) -> Schema {
        <QueueItem as JsonSchema>::json_schema(gen)
    }
}

/// Top-level schema bundle exposing all core FeS2 API v2 wire types under `$defs`.
#[derive(Debug, Clone, JsonSchema)]
#[schemars(title = "FeS2 API v2 Schema Bundle")]
pub struct ApiV2SchemaBundle {
    pub request: Request,
    pub outcome: Outcome,
    pub error: FesError,
    pub patch_op: PatchOp,
    pub rpc_envelope: RpcEnvelope,
}

/// Returns the JSON Schema document describing `Request`, `Outcome`, `FesError`, `PatchOp`, and `RpcEnvelope`.
pub fn api_v2_json_schema() -> Value {
    let schema = schemars::schema_for!(ApiV2SchemaBundle);
    serde_json::to_value(schema).unwrap_or(Value::Null)
}

/// Alias for [`api_v2_json_schema`] returning the API v2 JSON Schema bundle.
pub fn schema_bundle() -> Value {
    api_v2_json_schema()
}

/// Returns a lazily cached serialized JSON string of [`api_v2_json_schema`].
pub fn api_v2_json_schema_str() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| {
        serde_json::to_string(&api_v2_json_schema()).unwrap_or_else(|_| "{}".to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::{api_v2_json_schema, api_v2_json_schema_str};
    use crate::request::Request;
    use serde_json::Value;
    use std::collections::BTreeSet;

    #[test]
    fn bundle_defines_all_core_types_and_every_request_op() {
        let doc = api_v2_json_schema();
        assert!(doc["$schema"].as_str().is_some());
        let defs = doc["$defs"]
            .as_object()
            .expect("expected $defs object in JSON Schema");
        for name in ["Request", "Outcome", "FesError", "PatchOp", "RpcEnvelope"] {
            assert!(
                defs.contains_key(name),
                "schema $defs missing '{name}'; keys={:?}",
                defs.keys().collect::<Vec<_>>()
            );
        }

        let req_variants = defs["Request"]["oneOf"]
            .as_array()
            .expect("Request schema should be a oneOf tagged union");
        let mut ops = BTreeSet::new();
        for variant in req_variants {
            if let Some(op) = variant["properties"]["op"]["const"].as_str() {
                ops.insert(op.to_owned());
            } else if let Some(arr) = variant["properties"]["op"]["enum"].as_array() {
                for v in arr {
                    if let Some(op) = v.as_str() {
                        ops.insert(op.to_owned());
                    }
                }
            }
        }
        for &op in Request::http_rpc_op_names() {
            assert!(
                ops.contains(op),
                "Request JSON Schema missing HTTP RPC op '{op}'"
            );
        }
        for &op in Request::all_op_names() {
            assert!(ops.contains(op), "Request JSON Schema missing op '{op}'");
        }

        let cached: Value = serde_json::from_str(api_v2_json_schema_str()).unwrap();
        assert_eq!(cached, doc);
    }
}
