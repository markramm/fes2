//! The change feed: what changed in a library since a point a caller remembers.
//!
//! The index keeps a log of every change FeS2 makes or finds on disk, numbered in one sequence.
//! A caller passes back the `cursor` it was last given and gets what came after. The log lives in
//! the index cache, so it is per machine and starts again when the cache is rebuilt; a cursor
//! from an older cache gets `resync_required`. For history that survives anything, ask git:
//! `git` reports what changed between two commits instead.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_changes_limit() -> usize {
    500
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangesRequest {
    /// Where to start: a `cursor` from an earlier answer, a duration such as `2h` or `7d`, or a
    /// date (`2026-12-28`, RFC 3339). Omitted: the whole log that is still kept.
    #[serde(default)]
    pub since: Option<String>,
    /// Only changes in this KB.
    #[serde(default)]
    pub kb: Option<String>,
    /// The most log records to return; `next` in the answer resumes after the last one.
    #[serde(default = "default_changes_limit")]
    pub limit: usize,
    /// Report what changed in git instead of the log: `<rev>` (from that commit to `HEAD`) or
    /// `<rev>..<rev>`. Committed changes only, from git itself; needs no cache.
    #[serde(default)]
    pub git: Option<String>,
}

impl Default for ChangesRequest {
    fn default() -> Self {
        Self {
            since: None,
            kb: None,
            limit: default_changes_limit(),
            git: None,
        }
    }
}

/// One record in the change log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangeRecord {
    pub seq: u64,
    /// When FeS2 made or found the change (RFC 3339, UTC). An edit made outside FeS2 is found at
    /// the next sync, so this can be later than the edit itself.
    pub ts: String,
    pub kb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The file's path in the KB, when the change is to a file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The same names the daemon's events use: `entry.created`, `entry.patched`, `entry.moved`,
    /// `entry.deleted`, `meta.appended`, `lease.changed`, ...; `fs.changed` and `fs.removed` for
    /// a file FeS2 found changed or gone on disk.
    pub op: String,
    /// Who made the change: the caller's principal, or `external` for a change found on disk.
    pub actor: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_layers: Vec<String>,
}

/// The records for one entry (or one file that is not an entry), folded together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangedEntry {
    pub kb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The op of the latest record; `entry.deleted` or `fs.removed` means it is gone.
    pub last_op: String,
    pub last_ts: String,
    pub last_seq: u64,
    /// How many records the entry has in this answer.
    pub changes: usize,
    pub actors: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_layers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChangesOutcome {
    pub library: String,
    /// Pass this as `since` next time to get only what comes after.
    pub next: String,
    /// The `since` cursor came from another cache, or names records the log no longer keeps:
    /// reload what you hold, then continue from `next`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resync_required: bool,
    /// More records follow; ask again with `next`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    pub entries: Vec<ChangedEntry>,
    pub changes: Vec<ChangeRecord>,
}

/// What git says changed between two commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitChangesOutcome {
    pub library: String,
    pub from: String,
    pub to: String,
    pub commits: Vec<GitCommitSummary>,
    pub files: Vec<GitFileChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitCommitSummary {
    pub sha: String,
    pub author: String,
    /// The author date, RFC 3339.
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct GitFileChange {
    pub kb: String,
    /// The path in the KB at `to` (for a deleted file, at `from`).
    pub path: String,
    /// `added`, `modified`, `deleted` or `renamed`.
    pub status: String,
    /// The path at `from`, for a renamed file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_path: Option<String>,
    /// The entry now stored at `path`, if the index knows one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}
