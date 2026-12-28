//! Outcomes of the `fes kb` and `fes library` commands, which manage the KBs and libraries
//! registered in the operator's config and the library files it trusts.

use serde::{Deserialize, Serialize};

/// A single KB entry registered under `[libraries.<library>]` in operator config.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredKbEntry {
    pub library: String,
    pub kb: String,
    pub path: String,
    pub resolved_path: String,
    pub exists: bool,
    pub is_default_library: bool,
}

/// Outcome returned by `fes kb list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbListOutcome {
    pub config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_library: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_library_files: Vec<String>,
    pub kbs: Vec<RegisteredKbEntry>,
}

/// Outcome returned by `fes kb add` and `fes kb remove`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbRegistryWriteOutcome {
    pub action: String,
    pub config_path: String,
    pub library: String,
    pub kb: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
}

/// One discovered KB found by `fes kb discover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredKbEntry {
    pub kb: String,
    pub path: String,
    pub action: String,
}

/// Outcome returned by `fes kb discover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbDiscoverOutcome {
    pub config_path: String,
    pub library: String,
    pub root: String,
    pub added_count: usize,
    pub existing_count: usize,
    pub discovered: Vec<DiscoveredKbEntry>,
}

/// One KB entry processed by `fes kb import-v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedKbEntry {
    pub kb: String,
    pub raw_path: String,
    pub path: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Outcome returned by `fes kb import-v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbImportV1Outcome {
    pub config_path: String,
    pub source_config: String,
    pub library: String,
    pub dry_run: bool,
    pub skip_missing: bool,
    pub added_count: usize,
    pub existing_count: usize,
    pub conflict_count: usize,
    pub skipped_count: usize,
    pub entries: Vec<ImportedKbEntry>,
}

/// Outcome returned by `fes library trust`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryTrustOutcome {
    pub config_path: String,
    pub trusted_file: String,
    pub library: String,
    pub already_trusted: bool,
}

/// Summary of a configured `[libraries.<name>]` table in operator config (`fes library list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredLibrarySummary {
    pub name: String,
    pub is_default: bool,
    pub kb_count: usize,
    pub kbs: Vec<String>,
}

/// Status of one entry in `trusted_library_files` (`fes library list`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedLibraryFileInfo {
    pub path: String,
    pub resolved_path: String,
    pub exists: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
}

/// Outcome returned by `fes library list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryListOutcome {
    pub config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_library: Option<String>,
    pub libraries: Vec<RegisteredLibrarySummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trusted_library_files: Vec<TrustedLibraryFileInfo>,
}

/// Outcome returned by `fes library untrust`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryUntrustOutcome {
    pub config_path: String,
    pub untrusted_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    pub removed_count: usize,
}

/// One resolved KB entry in a library definition (`fes library which` / `diff`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryKbInfo {
    pub kb: String,
    pub path: String,
    pub read_only: bool,
    pub exists: bool,
}

/// A competing or shadowed library configuration discovered during resolution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShadowedLibraryConfig {
    pub source_kind: String,
    pub config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_name: Option<String>,
    pub reason: String,
    #[serde(default)]
    pub kb_count: usize,
}

/// Outcome returned by `fes library which`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryWhichOutcome {
    pub library_name: String,
    pub source_kind: String,
    pub active_config_path: String,
    pub precedence_reason: String,
    pub kbs: Vec<LibraryKbInfo>,
    #[serde(default)]
    pub shadowed_configs: Vec<ShadowedLibraryConfig>,
}

/// A KB present in both active and competing library definitions with differing settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryKbDrift {
    pub kb: String,
    pub active_path: String,
    pub other_path: String,
    pub path_differs: bool,
    pub active_read_only: bool,
    pub other_read_only: bool,
    pub read_only_differs: bool,
}

/// Outcome returned by `fes library diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryDiffOutcome {
    pub active_library: String,
    pub active_source_kind: String,
    pub active_config_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_library: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_source_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_config_path: Option<String>,
    pub has_competing_config: bool,
    pub has_drift: bool,
    pub status: String,
    #[serde(default)]
    pub only_in_active: Vec<LibraryKbInfo>,
    #[serde(default)]
    pub only_in_other: Vec<LibraryKbInfo>,
    #[serde(default)]
    pub drifted: Vec<LibraryKbDrift>,
    #[serde(default)]
    pub matching_count: usize,
}

/// Unified outcome wrapper for operator registry and trust CLI commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RegistryOutcome {
    List(KbListOutcome),
    Write(KbRegistryWriteOutcome),
    Discover(KbDiscoverOutcome),
    ImportV1(KbImportV1Outcome),
    Trust(LibraryTrustOutcome),
    Untrust(LibraryUntrustOutcome),
    LibraryList(LibraryListOutcome),
    Which(LibraryWhichOutcome),
    Diff(LibraryDiffOutcome),
}
