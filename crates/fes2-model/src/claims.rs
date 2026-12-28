//! The `claims` request and its outcome: each item of an entry's `claims` frontmatter list, with
//! the verification state recorded for it in `.kb/meta/`.

use crate::epistemic::EpistemicSummary;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request for standalone claims inspection (`fes claims <id>`, HTTP `op: "claims"`, MCP `kb_meta_list` `view: "claims"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimsRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
    #[serde(default, alias = "type", skip_serializing_if = "Option::is_none")]
    pub claim_type: Option<String>,
}

/// Active `.kb/meta/` (or inline fallback) verification state joined onto a single claim item.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimVerificationState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_by: Option<String>,
    #[serde(default)]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One frontmatter `claims[]` entry paired with its joined `.kb/meta/` verification state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimItem {
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_type: Option<String>,
    pub claim: Value,
    pub verification: ClaimVerificationState,
}

/// Outcome returned by `Request::Claims` (`fes claims <id>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimsOutcome {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub total_claims: usize,
    pub matched_claims: usize,
    pub claims: Vec<ClaimItem>,
    pub epistemic: EpistemicSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Returns `true` when `field_name` is an opt-in detail field for `entry_type`:
/// either named `"claims"` by default or declared with `detail: true` in `kb.yaml`.
pub fn is_detail_field(
    schema: Option<&crate::schema::KbSchema>,
    entry_type: &str,
    field_name: &str,
) -> bool {
    if field_name == "claims" {
        return true;
    }
    schema
        .and_then(|s| s.get_type_spec(entry_type))
        .and_then(|t| t.fields.get(field_name))
        .is_some_and(|f| f.detail)
}
