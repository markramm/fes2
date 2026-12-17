use crate::epistemic::{EpistemicState, EpistemicSummary, SpanInfo};
use crate::meta::{MetaRecord, StaleAnchorDiff, VerificationStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EntryProjection {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub path: String,
    pub content_hash: String,
    #[serde(default)]
    pub frontmatter_hash: String,
    #[serde(default)]
    pub body_hash: String,
    pub frontmatter_lines: (usize, usize),
    pub body_lines: (usize, usize),
    pub fields: BTreeMap<String, serde_json::Value>,
    pub epistemic: EpistemicSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<SpanInfo>,
    pub body: String,
    pub body_truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_tail: Vec<MetaRecordWithStatus>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta_tail_omitted: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_index: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaRecordWithStatus {
    pub record: MetaRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_status: Option<VerificationStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_diff: Option<StaleAnchorDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WriteOutcome {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub path: String,
    pub content_hash: String,
    #[serde(default)]
    pub frontmatter_hash: String,
    #[serde(default)]
    pub body_hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_layers: Vec<String>,
    pub dry_run: bool,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    pub epistemic_state: EpistemicState,
}
