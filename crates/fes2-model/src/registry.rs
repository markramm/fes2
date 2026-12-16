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

/// Outcome returned by `fes library trust`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryTrustOutcome {
    pub config_path: String,
    pub trusted_file: String,
    pub library: String,
    pub already_trusted: bool,
}

/// Unified outcome wrapper for operator registry and trust CLI commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RegistryOutcome {
    List(KbListOutcome),
    Write(KbRegistryWriteOutcome),
    Discover(KbDiscoverOutcome),
    Trust(LibraryTrustOutcome),
}
