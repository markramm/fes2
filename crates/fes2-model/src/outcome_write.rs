use crate::epistemic::{EpistemicState, EpistemicSummary, SpanInfo};
use crate::meta::{MetaRecord, StaleAnchorDiff, VerificationStatus};
use crate::meta_rebuild::MetaRebuildDiagnostic;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_fields: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_field_stale: Vec<MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_field_orphaned: Vec<MetaRebuildDiagnostic>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CacheGcEntry {
    pub path: String,
    pub bytes: u64,
    pub missing_roots: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companion_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CacheGcOutcome {
    pub cache_dir: String,
    pub dry_run: bool,
    pub scanned_dbs: usize,
    pub kept_dbs: usize,
    pub removed_dbs: usize,
    pub removed_files: usize,
    pub reclaimed_bytes: u64,
    pub removed: Vec<CacheGcEntry>,
}
