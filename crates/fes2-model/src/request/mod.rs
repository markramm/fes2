//! What a surface can ask the engine to do: one `Request` variant per command.

pub(crate) mod types;

use crate::artifact::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactIngestProvisoRequest,
    ArtifactSliceRequest, ArtifactVerifyRequest,
};
use crate::changes::ChangesRequest;
use crate::claims::ClaimsRequest;
use crate::epistemic::EpistemicState;
use crate::meta::{MetaIngestProvisoRequest, MetaInlineRequest, MetaKind, MetaStaleDiffRequest};
use crate::queue::workflows::{
    QueueAbsorbRequest, QueueAsksRequest, QueueCheckReadyRequest, QueueOldestRequest,
    QueueParkRequest, QueuePullNextRequest, QueueRetestDueRequest, QueueReviewQueueRequest,
    QueueReviewRequest, QueueSubmitRequest, QueueUnparkRequest,
};
use crate::queue::{
    CommitRequest, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueuePulseRequest,
    QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest,
};
pub use crate::request::types::{
    CacheGcRequest, FeedbackRequest, InitRequest, InitTemplate, MigrateRequest, PatchOp,
};
use crate::where_clause::WhereClause;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn default_true() -> bool {
    true
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn default_entry_type() -> String {
    "note".to_owned()
}

fn default_meta_target() -> String {
    "entry".to_owned()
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
    pub strip_sections: Vec<String>,
    pub from_index: bool,
}

/// How a query finds entries: by text, by embedding, or both.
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_score: Option<f64>,
    pub entry_type: Option<String>,
    pub entry_types: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_types: Vec<String>,
    pub tag: Option<String>,
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exclude_kbs: Vec<String>,
    #[serde(alias = "where")]
    pub where_clauses: Vec<WhereClause>,
    pub epistemic_filter: Option<EpistemicState>,
    pub has_meta: bool,
    pub meta_kinds: Vec<String>,
    pub group_by: Option<String>,
    pub sort: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub include_fields: bool,
    pub with_meta_fields: bool,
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
            min_score: None,
            entry_type: None,
            entry_types: Vec::new(),
            exclude_types: Vec::new(),
            tag: None,
            tags: Vec::new(),
            exclude_tags: Vec::new(),
            exclude_kbs: Vec::new(),
            where_clauses: Vec::new(),
            epistemic_filter: None,
            has_meta: false,
            meta_kinds: Vec::new(),
            group_by: None,
            sort: None,
            since: None,
            until: None,
            include_fields: false,
            with_meta_fields: false,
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
    pub with_meta_fields: bool,
    #[serde(default)]
    pub from_index: bool,
    #[serde(default)]
    pub outline: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub include: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

impl Default for GetRequest {
    fn default() -> Self {
        Self {
            kb: None,
            id: String::new(),
            max_body_lines: None,
            include_fields: true,
            with_meta_fields: false,
            from_index: false,
            outline: false,
            include: Vec::new(),
            fields: Vec::new(),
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
    #[serde(default)]
    pub force: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub validate_link_targets: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MoveRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub new_rel_path: String,
    #[serde(default)]
    pub expect_hash: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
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
    #[serde(default)]
    pub force: bool,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MetaListRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default)]
    pub kind: Option<MetaKind>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub stale_only: bool,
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
    /// Return the per-KB rollup only: `findings` is empty (and `truncated` set when any were
    /// omitted) unless `limit` asks for a sample. Text/markdown views never list findings.
    pub summary: bool,
    /// List an undeclared field once per entry instead of once per type and field.
    pub ungrouped: bool,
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
        CacheGc(CacheGcRequest) => "cache_gc",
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
        Claims(ClaimsRequest) => "claims",
        Changes(ChangesRequest) => "changes",
        MetaStaleDiff(MetaStaleDiffRequest) => "meta_stale_diff",
        MetaIngestProviso(MetaIngestProvisoRequest) => "meta_ingest_proviso",
        MetaInline(MetaInlineRequest) => "meta_inline",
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
        QueueUnpark(QueueUnparkRequest) => "queue_unpark",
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
    // A misspelled field must not be dropped: `expectHash` for `expect_hash` would otherwise
    // write without its conflict check.
    let mut unknown: Vec<String> = Vec::new();
    let parsed = serde_ignored::deserialize(val, |path| unknown.push(path.to_string()))
        .map_err(|e: serde_json::Error| e.to_string())?;
    match unknown.as_slice() {
        [] => Ok(parsed),
        [one] => Err(format!("unknown field `{one}` in `params`")),
        many => Err(format!(
            "unknown fields in `params`: `{}`",
            many.join("`, `")
        )),
    }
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
