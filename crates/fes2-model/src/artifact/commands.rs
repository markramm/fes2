//! The requests and outcomes of the `fes artifact` commands: attach, attach a layer, ingest, verify
//! and slice.

use super::{ArtifactLayerKind, ArtifactLayerRecord};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ArtifactAttachRequest {
    pub kb: Option<String>,
    pub file: Option<PathBuf>,
    pub archive_root: Option<String>,
    pub source_hash: Option<String>,
    pub source_ref: Option<String>,
    pub capture_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactAttachLayerRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub source_hash: String,
    pub layer_kind: ArtifactLayerKind,
    #[serde(default)]
    pub file: Option<PathBuf>,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub archive_root: Option<String>,
    #[serde(default)]
    pub layer_hash: Option<String>,
    #[serde(default)]
    pub processor: Option<String>,
    #[serde(default)]
    pub verbatim_text_layer: Option<bool>,
    #[serde(default)]
    pub supersedes_layer_hash: Option<String>,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub capture_id: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactIngestProvisoRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub payload: serde_json::Value,
    #[serde(default)]
    pub archive_root: Option<String>,
    #[serde(default)]
    pub processor: Option<String>,
    #[serde(default)]
    pub supersedes_layer_hash: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ArtifactVerifyRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSliceRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub hash: String,
    #[serde(default)]
    pub layer_hash: Option<String>,
    pub locator: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactAttachOutcome {
    pub library: String,
    pub kb: String,
    pub source_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    pub zero_copy: bool,
    pub created_blobs: usize,
    pub records: Vec<ArtifactLayerRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded_layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_entries: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactVerifyIssueKind {
    MissingFile,
    NotInManifest,
    HashMismatch,
    UnsafePath,
    MissingArchiveRoot,
    CorruptManifest,
    ArchiveError,
}

impl ArtifactVerifyIssueKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MissingFile => "missing_file",
            Self::NotInManifest => "not_in_manifest",
            Self::HashMismatch => "hash_mismatch",
            Self::UnsafePath => "unsafe_path",
            Self::MissingArchiveRoot => "missing_archive_root",
            Self::CorruptManifest => "corrupt_manifest",
            Self::ArchiveError => "archive_error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactVerifyIssue {
    pub kb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    pub expected_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_hash: Option<String>,
    pub kind: ArtifactVerifyIssueKind,
    pub path: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactVerifyOutcome {
    pub library: String,
    pub checked_kbs: Vec<String>,
    pub checked_artifacts: usize,
    pub verified_count: usize,
    pub error_count: usize,
    pub issues: Vec<ArtifactVerifyIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactSliceOutcome {
    pub library: String,
    pub kb: String,
    pub source_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    pub locator: String,
    pub start_line: usize,
    pub end_line: usize,
    pub total_lines: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verbatim_text_layer: Option<bool>,
    pub slice_sha256: String,
    pub content: String,
}
