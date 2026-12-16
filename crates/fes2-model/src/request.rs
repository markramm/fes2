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

fn default_true() -> bool {
    true
}

fn default_query_limit() -> usize {
    25
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OrientRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub budget_words: Option<usize>,
    #[serde(default)]
    pub claim_worker: Option<String>,
    #[serde(default)]
    pub claim_ttl_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryRequest {
    #[serde(default)]
    pub kbs: Vec<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub entry_type: Option<String>,
    #[serde(default)]
    pub entry_types: Vec<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub where_clauses: Vec<(String, String)>,
    #[serde(default)]
    pub epistemic_filter: Option<EpistemicState>,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub until: Option<String>,
    #[serde(default)]
    pub include_fields: bool,
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default = "default_query_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

impl Default for QueryRequest {
    fn default() -> Self {
        Self {
            kbs: Vec::new(),
            text: None,
            entry_type: None,
            entry_types: Vec::new(),
            tag: None,
            tags: Vec::new(),
            where_clauses: Vec::new(),
            epistemic_filter: None,
            group_by: None,
            sort: None,
            since: None,
            until: None,
            include_fields: false,
            fields: Vec::new(),
            limit: default_query_limit(),
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GetRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub max_body_lines: Option<usize>,
    #[serde(default = "default_true")]
    pub include_fields: bool,
}

impl Default for GetRequest {
    fn default() -> Self {
        Self {
            kb: None,
            id: String::new(),
            max_body_lines: None,
            include_fields: true,
        }
    }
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NeighborsRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub depth: Option<usize>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default)]
    pub relations: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LintRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default)]
    pub rules: Vec<String>,
    #[serde(default)]
    pub min_severity: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub permissive: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MigrateRequest {
    pub source: std::path::PathBuf,
    #[serde(default)]
    pub out: Option<std::path::PathBuf>,
    #[serde(default)]
    pub in_place: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub max_entries: Option<usize>,
    #[serde(default)]
    pub kb_name: Option<String>,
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
    Migrate(MigrateRequest),
    Sync { kb: Option<String> },
    Health,
}
