//! Worker claim leases on queue entries, and where each one is recorded.

use crate::entry_key::EntryKey;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Where a lease is recorded, and so who can see it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LeaseScope {
    /// Only in this machine's lease store (`<cache_dir>/leases.db`).
    #[default]
    LocalCache,
    /// Also in the KB's files (`--durable` or `write_through: true`).
    Durable,
}

impl LeaseScope {
    /// Short wording for text and markdown views.
    pub fn label(self) -> &'static str {
        match self {
            Self::LocalCache => "local cache: this machine only",
            Self::Durable => "durable: on disk",
        }
    }
}

/// A worker's claim on an entry until `expires_at`. Leases live in SQLite only, never in the KB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LeaseRecord {
    pub kb: String,
    pub id: String,
    pub worker_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub claimed_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    #[serde(default)]
    pub scope: LeaseScope,
}

impl LeaseRecord {
    /// The entry this lease is on.
    pub fn key(&self) -> EntryKey {
        EntryKey::new(self.kb.as_str(), self.id.as_str())
    }
}
