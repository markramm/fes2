use crate::artifact::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactIngestProvisoRequest,
    ArtifactSliceRequest, ArtifactVerifyRequest,
};
use crate::epistemic::EpistemicState;
use crate::meta::{MetaIngestProvisoRequest, MetaKind, MetaStaleDiffRequest};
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
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Starter `kb.yaml` templates supporting progressive formalization across team archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// Product-planning & visual design workspace (comps, framework notes, ADRs, designs, milestones, backlog).
    Vibecheck,
    /// Minimal empty v2 `kb.yaml` with `note` only.
    Empty,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    ReplaceBody {
        content: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct OrientRequest {
    pub kb: Option<String>,
    pub profile: Option<String>,
    pub id: Option<String>,
    pub budget_words: Option<usize>,
    pub claim_worker: Option<String>,
    pub claim_ttl_secs: Option<u64>,
    #[serde(alias = "durable")]
    pub claim_durable: bool,
    pub cold_copy: bool,
    pub from_index: bool,
}

/// Retrieval mode for `QueryRequest` (ADR-0004).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct QueryRequest {
    pub kbs: Vec<String>,
    pub text: Option<String>,
    pub mode: SearchMode,
    pub rerank: bool,
    pub entry_type: Option<String>,
    pub entry_types: Vec<String>,
    pub tag: Option<String>,
    pub tags: Vec<String>,
    #[serde(alias = "where")]
    pub where_clauses: Vec<WhereClause>,
    pub epistemic_filter: Option<EpistemicState>,
    pub group_by: Option<String>,
    pub sort: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub include_fields: bool,
    pub fields: Vec<String>,
    pub facets_only: bool,
    pub limit: usize,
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
            facets_only: false,
            limit: 25,
            offset: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SectionRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub heading: Option<String>,
    #[serde(default)]
    pub block: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct PatchRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_body_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_frontmatter_hash: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub ops: Vec<PatchOp>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MoveRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub new_rel_path: String,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetaResolveRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub challenge_id: String,
    #[serde(default)]
    pub author: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetaListRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub kind: Option<MetaKind>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct SchemaRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_type: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LintRequest {
    pub kb: Option<String>,
    pub rules: Vec<String>,
    pub min_severity: Option<String>,
    pub limit: Option<usize>,
    pub permissive: bool,
    /// Emphasize per-KB rollup summary (omitting per-finding lines in text/markdown views).
    pub summary: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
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

macro_rules! define_request_enum {
    (
        local: [ $( $lvar:ident ( $lty:ty ) => $lname:literal ),* $(,)? ],
        http:  [ $( $hvar:ident ( $hty:ty ) => $hname:literal ),* $(,)? ]
    ) => {
        #[derive(Debug, Clone, Serialize, JsonSchema)]
        #[serde(tag = "op", content = "params", rename_all = "snake_case")]
        pub enum Request {
            $( $lvar($lty), )*
            $( $hvar($hty), )*
            Sync {
                #[serde(default)]
                kb: Option<String>,
                #[serde(default)]
                embed: bool,
            },
            Health,
        }

        impl Request {
            /// Complete list of every `Request` op wire name (including host-local ops).
            pub const ALL_OP_NAMES: &'static [&'static str] = &[
                $( $lname, )*
                $( $hname, )*
                "sync",
                "health",
            ];

            /// Complete list of ops exposed over HTTP `POST /api/v2/rpc` (excludes host-local ops).
            pub const HTTP_RPC_OP_NAMES: &'static [&'static str] = &[
                $( $hname, )*
                "sync",
                "health",
            ];

            pub const fn all_op_names() -> &'static [&'static str] {
                Self::ALL_OP_NAMES
            }

            pub const fn http_rpc_op_names() -> &'static [&'static str] {
                Self::HTTP_RPC_OP_NAMES
            }

            pub const fn is_host_local_only(&self) -> bool {
                match self {
                    $( Self::$lvar(_) => true, )*
                    $( Self::$hvar(_) => false, )*
                    Self::Sync { .. } | Self::Health => false,
                }
            }

            pub const fn op_name(&self) -> &'static str {
                match self {
                    $( Self::$lvar(_) => $lname, )*
                    $( Self::$hvar(_) => $hname, )*
                    Self::Sync { .. } => "sync",
                    Self::Health => "health",
                }
            }
        }

        fn decode_request_op(
            op: &str,
            params: Option<serde_json::Value>,
        ) -> Result<Request, String> {
            match op {
                $( $lname => parse_req_params::<$lty>(params).map(Request::$lvar), )*
                $( $hname => parse_req_params::<$hty>(params).map(Request::$hvar), )*
                "sync" => parse_req_params::<SyncParams>(params).map(|s| Request::Sync {
                    kb: s.kb,
                    embed: s.embed,
                }),
                "health" => decode_unit_op("health", params, Request::Health),
                other => Err(format!("unknown op `{other}`")),
            }
        }
    };
}

define_request_enum! {
    local: [
        Init(InitRequest) => "init",
        Feedback(FeedbackRequest) => "feedback",
        Migrate(MigrateRequest) => "migrate",
    ],
    http: [
        Orient(OrientRequest) => "orient",
        Query(QueryRequest) => "query",
        Get(GetRequest) => "get",
        GetMany(Vec<GetRequest>) => "get_many",
        Section(SectionRequest) => "section",
        Create(CreateRequest) => "create",
        Patch(PatchRequest) => "patch",
        Move(MoveRequest) => "move",
        Delete(DeleteRequest) => "delete",
        MetaAppend(MetaAppendRequest) => "meta_append",
        MetaResolve(MetaResolveRequest) => "meta_resolve",
        MetaList(MetaListRequest) => "meta_list",
        MetaStaleDiff(MetaStaleDiffRequest) => "meta_stale_diff",
        MetaIngestProviso(MetaIngestProvisoRequest) => "meta_ingest_proviso",
        Neighbors(NeighborsRequest) => "neighbors",
        Schema(SchemaRequest) => "schema",
        Lint(LintRequest) => "lint",
        QueueBoard(QueueBoardRequest) => "queue_board",
        QueueReady(QueueReadyRequest) => "queue_ready",
        QueueCheckReady(QueueCheckReadyRequest) => "queue_check_ready",
        QueueReviewQueue(QueueReviewQueueRequest) => "queue_review_queue",
        QueueOldest(QueueOldestRequest) => "queue_oldest",
        QueueRetestDue(QueueRetestDueRequest) => "queue_retest_due",
        QueueAsks(QueueAsksRequest) => "queue_asks",
        QueuePullNext(QueuePullNextRequest) => "queue_pull_next",
        QueueClaim(QueueClaimRequest) => "queue_claim",
        QueueHeartbeat(QueueHeartbeatRequest) => "queue_heartbeat",
        QueueRelease(QueueReleaseRequest) => "queue_release",
        QueueSubmit(QueueSubmitRequest) => "queue_submit",
        QueueReview(QueueReviewRequest) => "queue_review",
        QueuePark(QueueParkRequest) => "queue_park",
        QueueAbsorb(QueueAbsorbRequest) => "queue_absorb",
        QueueTransition(QueueTransitionRequest) => "queue_transition",
        QueuePulse(QueuePulseRequest) => "queue_pulse",
        Commit(CommitRequest) => "commit",
        ArtifactAttach(ArtifactAttachRequest) => "artifact_attach",
        ArtifactAttachLayer(ArtifactAttachLayerRequest) => "artifact_attach_layer",
        ArtifactIngestProviso(ArtifactIngestProvisoRequest) => "artifact_ingest_proviso",
        ArtifactVerify(ArtifactVerifyRequest) => "artifact_verify",
        ArtifactSlice(ArtifactSliceRequest) => "artifact_slice",
    ]
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SyncParams {
    kb: Option<String>,
    embed: bool,
}

fn parse_req_params<T: serde::de::DeserializeOwned>(
    params: Option<serde_json::Value>,
) -> Result<T, String> {
    let val = params.ok_or_else(|| "missing field `params`".to_owned())?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

fn decode_unit_op(
    op: &str,
    params: Option<serde_json::Value>,
    req: Request,
) -> Result<Request, String> {
    match params {
        None => Ok(req),
        Some(serde_json::Value::Object(map)) if map.is_empty() => Ok(req),
        Some(_) => Err(format!(
            "op '{op}' accepts no params (omit 'params' or pass empty object '{{}}')"
        )),
    }
}

impl<'de> Deserialize<'de> for Request {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let serde_json::Value::Object(mut obj) = serde_json::Value::deserialize(deserializer)?
        else {
            return Err(serde::de::Error::custom("expected JSON object for Request"));
        };
        let Some(serde_json::Value::String(op)) = obj.remove("op") else {
            return Err(serde::de::Error::custom("missing or non-string field `op`"));
        };
        let params = obj.remove("params");
        if let Some(extra) = obj.keys().next() {
            return Err(serde::de::Error::custom(format!(
                "unknown field `{extra}`, expected `op` or `params`"
            )));
        }
        decode_request_op(&op, params).map_err(serde::de::Error::custom)
    }
}
