use crate::epistemic::EpistemicState;
use crate::meta::MetaKind;
use crate::queue::{
    CommitRequest, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueuePulseRequest,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
use crate::queue_workflows::{
    QueueAbsorbRequest, QueueAsksRequest, QueueCheckReadyRequest, QueueOldestRequest,
    QueueParkRequest, QueuePullNextRequest, QueueRetestDueRequest, QueueReviewQueueRequest,
    QueueReviewRequest, QueueSubmitRequest,
};
use crate::where_clause::WhereClause;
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
    /// Editorial drafting, revision, and adversarial fact-checking workflow (drafts, claims, sources, notes).
    Editorial,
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
    #[serde(default = "default_cwd")]
    pub dir: std::path::PathBuf,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_init_template")]
    pub template: InitTemplate,
}

fn default_cwd() -> std::path::PathBuf {
    std::path::PathBuf::from(".")
}

fn default_init_template() -> InitTemplate {
    InitTemplate::Notes
}

fn default_true() -> bool {
    true
}

fn default_query_limit() -> usize {
    25
}

fn default_entry_type() -> String {
    "note".to_owned()
}

fn default_meta_target() -> String {
    "entry".to_owned()
}

fn default_feedback_persona() -> String {
    "agent".to_owned()
}

fn default_feedback_context() -> String {
    "rpc".to_owned()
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
    #[serde(default, alias = "durable")]
    pub claim_durable: bool,
    #[serde(default)]
    pub cold_copy: bool,
    #[serde(default)]
    pub from_index: bool,
}

/// Retrieval mode for `QueryRequest` (ADR-0004).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Lexical,
    Semantic,
    Hybrid,
}

impl SearchMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::Semantic => "semantic",
            Self::Hybrid => "hybrid",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryRequest {
    #[serde(default)]
    pub kbs: Vec<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub mode: SearchMode,
    #[serde(default)]
    pub rerank: bool,
    #[serde(default)]
    pub entry_type: Option<String>,
    #[serde(default)]
    pub entry_types: Vec<String>,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, alias = "where")]
    pub where_clauses: Vec<WhereClause>,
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
            mode: SearchMode::Lexical,
            rerank: false,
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
    #[serde(default)]
    pub from_index: bool,
}

impl Default for GetRequest {
    fn default() -> Self {
        Self {
            kb: None,
            id: String::new(),
            max_body_lines: None,
            include_fields: true,
            from_index: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SectionRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub heading: Option<String>,
    #[serde(default)]
    pub block: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default = "default_entry_type")]
    pub entry_type: String,
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub ops: Vec<PatchOp>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub new_rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub purge_meta: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaAppendRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub author: String,
    pub kind: MetaKind,
    #[serde(default = "default_meta_target")]
    pub target: String,
    #[serde(default)]
    pub quote: Option<String>,
    #[serde(default)]
    pub source_ref: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub verdict: Option<String>,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default)]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaResolveRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub challenge_id: String,
    #[serde(default)]
    pub author: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaListRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub kind: Option<MetaKind>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaRequest {
    #[serde(default)]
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
    /// Emphasize per-KB rollup summary (omitting per-finding lines in text/markdown views).
    #[serde(default)]
    pub summary: bool,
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
    /// Override target KB name during migration.
    #[serde(default)]
    pub kb_name: Option<String>,
    /// Pre-flight ID pinning mode: insert missing `id:` lines while preserving existing IDs and bodies.
    #[serde(default)]
    pub pin_ids: bool,
    /// Normalize legacy `type:` spelling drift into canonical kebab-case schema type names.
    #[serde(default)]
    pub normalize_types: bool,
    /// Optional YAML/JSON mapping file of explicit legacy-to-canonical type overrides.
    #[serde(default)]
    pub type_map: Option<std::path::PathBuf>,
    /// Rewrite unambiguous bare `[[slug]]` cross-KB wikilinks to `[[target-kb:slug]]`.
    #[serde(default)]
    pub qualify_cross_kb_links: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackRequest {
    #[serde(default = "default_cwd")]
    pub dir: std::path::PathBuf,
    pub slug: String,
    #[serde(default = "default_feedback_persona")]
    pub persona: String,
    #[serde(default = "default_feedback_context")]
    pub command_context: String,
    pub friction: String,
    #[serde(default)]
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
    QueueCheckReady(QueueCheckReadyRequest),
    QueueReviewQueue(QueueReviewQueueRequest),
    QueueOldest(QueueOldestRequest),
    QueueRetestDue(QueueRetestDueRequest),
    QueueAsks(QueueAsksRequest),
    QueuePullNext(QueuePullNextRequest),
    QueueClaim(QueueClaimRequest),
    QueueHeartbeat(QueueHeartbeatRequest),
    QueueRelease(QueueReleaseRequest),
    QueueSubmit(QueueSubmitRequest),
    QueueReview(QueueReviewRequest),
    QueuePark(QueueParkRequest),
    QueueAbsorb(QueueAbsorbRequest),
    QueueTransition(QueueTransitionRequest),
    QueuePulse(QueuePulseRequest),
    Commit(CommitRequest),
    Migrate(MigrateRequest),
    Sync {
        kb: Option<String>,
        #[serde(default)]
        embed: bool,
    },
    Health,
}
