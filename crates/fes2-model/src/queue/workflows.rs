//! Requests and outcomes for the queue commands that act on one item or one view: readiness
//! checks, the review queue, oldest items, retests due, asks, pull-next, submit, review, park,
//! unpark and absorb.

use crate::lease::LeaseRecord;
use crate::queue::QueueItem;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn default_queue_limit() -> usize {
    25
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueCheckReadyRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueCheckReadyOutcome {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub ready: bool,
    pub status: String,
    pub effective_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_lease: Option<LeaseRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_ttl_remaining_secs: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_blocked_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_depends_on: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_gates: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_awaiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest_after: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReviewQueueRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReviewQueueOutcome {
    pub library: String,
    pub total: usize,
    pub items: Vec<QueueItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueOldestRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueOldestItem {
    #[serde(flatten)]
    pub item: QueueItem,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    pub mtime_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueOldestOutcome {
    pub library: String,
    pub total_ready: usize,
    pub items: Vec<QueueOldestItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueRetestDueRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default)]
    pub undated: bool,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueParkedItem {
    pub item: QueueItem,
    pub parked_awaiting: Option<String>,
    pub retest_after: Option<String>,
}

impl Serialize for QueueParkedItem {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut merged = self.item.clone();
        if self.parked_awaiting.is_some() {
            merged.parked_awaiting = self.parked_awaiting.clone();
            merged.parked = true;
        }
        if self.retest_after.is_some() {
            merged.retest_after = self.retest_after.clone();
        }
        merged.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for QueueParkedItem {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let item = QueueItem::deserialize(deserializer)?;
        let parked_awaiting = item.parked_awaiting.clone();
        let retest_after = item.retest_after.clone();
        Ok(Self {
            item,
            parked_awaiting,
            retest_after,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueRetestDueOutcome {
    pub library: String,
    pub total: usize,
    pub items: Vec<QueueParkedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueAsksRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default, rename = "for", alias = "for_actor")]
    pub for_actor: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default = "default_queue_limit")]
    pub limit: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueAskSpec {
    #[serde(
        default,
        rename = "for",
        alias = "for_actor",
        skip_serializing_if = "Option::is_none"
    )]
    pub for_actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unblocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedupe: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueAskItem {
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<f64>,
    pub ask: QueueAskSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_awaiting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest_after: Option<String>,
    pub from_fallback: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueueAsksOutcome {
    pub library: String,
    pub total: usize,
    pub items: Vec<QueueAskItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueuePullNextRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "crate::json_schema::nullable_u64_schema")]
    pub ttl_secs: Option<u64>,
    #[serde(default)]
    pub durable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_prefixes: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub leaf_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orient_profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_words: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueuePullNextOutcome {
    pub library: String,
    pub claimed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<QueueItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orient: Option<Box<crate::OrientOutcome>>,
    /// Set when other machines cannot see a lease in this reply, or when the brief of the claimed
    /// item could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueSubmitRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
}

impl ReviewVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReviewRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub verdict: ReviewVerdict,
    #[serde(default)]
    pub reviewer: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueReviewOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub verdict: ReviewVerdict,
    pub from_status: String,
    pub to_status: String,
    pub review_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueParkRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    pub awaiting: String,
    #[serde(default)]
    pub retest_after: Option<String>,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueUnparkRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueueAbsorbRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub worker_id: Option<String>,
    pub note: String,
}
