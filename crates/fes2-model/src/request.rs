use crate::epistemic::EpistemicState;
use crate::meta::MetaKind;
use crate::queue::{
    CommitRequest, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueuePulseRequest,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Starter `kb.yaml` templates supporting progressive formalization across team archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InitTemplate {
    /// Zero-ceremony progressive formalization (notes, claims/hypotheses, syntheses).
    Notes,
    /// Truth-functional research & discovery (observations, hypotheses, claims, sources, syntheses, tickets).
    Research,
    /// Software architecture & pull-kanban (notes, ADRs, components, validations, conventions, backlog).
    Software,
    /// Minimal empty v2 `kb.yaml` with `note` only.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PatchOp {
    Set {
        field: String,
        value: serde_json::Value,
    },
    Append {
        field: String,
        value: serde_json::Value,
    },
    Remove {
        field: String,
        value: serde_json::Value,
    },
    Unset {
        field: String,
    },
    ReplaceSection {
        heading: String,
        content: String,
    },
    AppendSection {
        heading: String,
        content: String,
    },
    ReplaceBlock {
        block_id: String,
        content: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitRequest {
    pub dir: std::path::PathBuf,
    pub name: Option<String>,
    pub template: InitTemplate,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrientRequest {
    pub kb: Option<String>,
    pub profile: Option<String>,
    pub id: Option<String>,
    pub budget_words: Option<usize>,
    #[serde(default)]
    pub claim_worker: Option<String>,
    #[serde(default)]
    pub claim_ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryRequest {
    pub kbs: Vec<String>,
    pub text: Option<String>,
    pub entry_type: Option<String>,
    pub tag: Option<String>,
    pub where_clauses: Vec<(String, String)>,
    pub epistemic_filter: Option<EpistemicState>,
    pub group_by: Option<String>,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRequest {
    pub kb: Option<String>,
    pub id: String,
    pub max_body_lines: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionRequest {
    pub kb: Option<String>,
    pub id: String,
    pub heading: Option<String>,
    pub block: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRequest {
    pub kb: Option<String>,
    pub entry_type: String,
    pub id: Option<String>,
    pub title: String,
    pub summary: Option<String>,
    pub tags: Vec<String>,
    pub fields: BTreeMap<String, serde_json::Value>,
    pub body: String,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchRequest {
    pub kb: Option<String>,
    pub id: String,
    pub expect_hash: Option<String>,
    pub reason: Option<String>,
    pub ops: Vec<PatchOp>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveRequest {
    pub kb: Option<String>,
    pub id: String,
    pub new_rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteRequest {
    pub kb: Option<String>,
    pub id: String,
    pub expect_hash: Option<String>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaAppendRequest {
    pub kb: Option<String>,
    pub id: String,
    pub author: String,
    pub kind: MetaKind,
    pub target: String,
    pub quote: Option<String>,
    pub source_ref: Option<String>,
    pub scope: Option<String>,
    pub verdict: Option<String>,
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaResolveRequest {
    pub kb: Option<String>,
    pub id: String,
    pub challenge_id: String,
    pub author: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaListRequest {
    pub kb: Option<String>,
    pub id: String,
    pub kind: Option<MetaKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeighborsRequest {
    pub kb: Option<String>,
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LintRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackRequest {
    pub dir: std::path::PathBuf,
    pub slug: String,
    pub persona: String,
    pub command_context: String,
    pub friction: String,
    pub worked_well: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", content = "params", rename_all = "snake_case")]
pub enum Request {
    Init(InitRequest),
    Orient(OrientRequest),
    Query(QueryRequest),
    Get(GetRequest),
    GetMany(Vec<GetRequest>),
    Section(SectionRequest),
    Create(CreateRequest),
    Patch(PatchRequest),
    Move(MoveRequest),
    Delete(DeleteRequest),
    MetaAppend(MetaAppendRequest),
    MetaResolve(MetaResolveRequest),
    MetaList(MetaListRequest),
    Neighbors(NeighborsRequest),
    Schema(SchemaRequest),
    Lint(LintRequest),
    Feedback(FeedbackRequest),
    QueueBoard(QueueBoardRequest),
    QueueReady(QueueReadyRequest),
    QueueClaim(QueueClaimRequest),
    QueueHeartbeat(QueueHeartbeatRequest),
    QueueRelease(QueueReleaseRequest),
    QueueTransition(QueueTransitionRequest),
    QueuePulse(QueuePulseRequest),
    Commit(CommitRequest),
    Sync { kb: Option<String> },
    Health,
}
