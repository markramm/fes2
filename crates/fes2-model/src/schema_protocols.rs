use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Resolved `protocols.claimable` configuration surfaced by `fes schema` and `fes orient`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimableProtocolSummary {
    pub state: String,
    pub assignee: String,
    pub priority: String,
    pub rank: String,
    pub blocked_by: String,
    pub parked_awaiting: String,
    pub retest_after: String,
    pub ask: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dispatchable_states: Vec<String>,
    pub effective_in_progress_state: String,
    pub review_state: String,
    pub approved_state: String,
    #[serde(default)]
    pub write_through: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "crate::json_schema::nullable_u64_schema")]
    pub default_ttl_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub claimable_states: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub allow_reclaim_in_progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub park_until: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub ask_fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_id_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_assignees: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_if_present: Vec<String>,
    #[serde(default = "default_true")]
    pub exclude_blocked: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exclude_fields: BTreeMap<String, Vec<serde_json::Value>>,
}

/// Structured protocol bindings surfaced on `KbTypeSummary` in `fes schema` and `fes orient`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TypeProtocolsSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimable: Option<ClaimableProtocolSummary>,
}
