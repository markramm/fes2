//! Outcomes that describe one entry: its projection (fields, hashes, outline, meta records), the
//! result of a write, and the report from cache garbage collection.

use crate::epistemic::{EpistemicState, EpistemicSummary, SpanInfo};
use crate::meta::kb_meta::KbMetaView;
use crate::meta::rebuild::MetaRebuildDiagnostic;
use crate::meta::{MetaRecord, StaleAnchorDiff, VerificationStatus};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OutlineHeading {
    pub level: u8,
    pub text: String,
    pub start_line: usize,
    pub end_line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OutlineBlockAnchor {
    pub block_id: String,
    pub start_line: usize,
    pub end_line: usize,
    pub line: usize,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EntryOutline {
    pub headings: Vec<OutlineHeading>,
    pub block_anchors: Vec<OutlineBlockAnchor>,
    pub total_lines: usize,
    pub total_bytes: usize,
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
    #[serde(default)]
    pub fields: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_fields: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kb_meta: Option<KbMetaView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_field_stale: Vec<MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_field_orphaned: Vec<MetaRebuildDiagnostic>,
    pub epistemic: EpistemicSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<SpanInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<EntryOutline>,
    pub body: String,
    pub body_truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_tail: Vec<MetaRecordWithStatus>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta_tail_omitted: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub omitted: Vec<String>,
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

/// One wikilink or relative Markdown link rewritten (or previewed on `--dry-run`) during `move`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LinkRewriteRecord {
    pub kb: String,
    pub path: String,
    pub line: usize,
    pub from: String,
    pub to: String,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_rewrites: Vec<LinkRewriteRecord>,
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
