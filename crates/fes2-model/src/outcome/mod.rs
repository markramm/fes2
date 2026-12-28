//! What each request returns: one `Outcome` variant per command, as surfaces render it.

pub(crate) mod lint;
pub(crate) mod write;

use crate::artifact::{ArtifactAttachOutcome, ArtifactSliceOutcome, ArtifactVerifyOutcome};
use crate::authz::{RetentionPolicy, StorageKind};
use crate::claims::ClaimsOutcome;
use crate::epistemic::{EpistemicState, EpistemicSummary, MatchVerdict};
use crate::error::{ErrorCode, FesError};
use crate::lease::LeaseRecord;
use crate::meta::{MetaInlineOutcome, MetaStaleDiffOutcome};
pub use crate::outcome::lint::{
    BrokenLinkBreakdown, BrokenLinkClassification, KbLintSummary, LintFinding, LintOutcome,
    LintSeverity, QualifiedLinkDetail,
};
pub use crate::outcome::write::{
    CacheGcEntry, CacheGcOutcome, EntryOutline, EntryProjection, MetaRecordWithStatus,
    OutlineBlockAnchor, OutlineHeading, WriteOutcome,
};
use crate::queue::workflows::{
    QueueAsksOutcome, QueueCheckReadyOutcome, QueueOldestOutcome, QueuePullNextOutcome,
    QueueRetestDueOutcome, QueueReviewOutcome, QueueReviewQueueOutcome,
};
use crate::queue::{CommitOutcome, QueueBoardOutcome, QueuePulseOutcome, QueueReadyOutcome};
use crate::request::InitTemplate;
use crate::schema::{DedupeSpec, OrientProfileSpec, StateMachineSpec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const KNOWN_LINT_RULES: &[&str] = &[
    "frontmatter_syntax",
    "corrupt_meta",
    "duplicate_id",
    "duplicate_dedupe_key",
    "orphan_meta",
    "schema_validation",
    "enforce_path",
    "claimable_ready_gate",
    "unclearable_blocker",
    "broken_link",
    "missing_asset",
    "outside_kb_root",
    "relation_topology",
    "status_epistemic_mismatch",
    "stale_verification",
    "compromised_premise",
    "artifact_integrity",
    "unsupported_meta_format",
    "unknown_field_type",
    "unknown_schema_key",
    "refused_meta_fields",
    "readme_not_an_entry",
];

fn default_hop() -> usize {
    1
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EntryHit {
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub path: String,
    pub content_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub epistemic_state: EpistemicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meta_fields: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub body_truncated_by_model: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FacetBucket {
    pub value: String,
    pub count: usize,
}

/// Fixed-point quantity aggregation bucket partitioned by `(unit, kind)` over summable hits (ADR-0007 §4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QuantityAggregation {
    pub unit: String,
    pub kind: String,
    pub count: usize,
    pub entry_count: usize,
    pub sum_micros: i64,
    pub sum: f64,
    pub avg: f64,
    pub min_micros: i64,
    pub min: f64,
    pub max_micros: i64,
    pub max: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnreadableKb {
    pub kb: String,
    pub path: String,
    pub error_code: ErrorCode,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct QueryOutcome {
    pub library: String,
    pub match_verdict: MatchVerdict,
    pub match_basis: Vec<String>,
    pub searched: Vec<String>,
    pub not_searched: Vec<String>,
    pub total: usize,
    pub hits: Vec<EntryHit>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tag_matches: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub identifier_matches: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub facets: BTreeMap<String, Vec<FacetBucket>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub aggregations: BTreeMap<String, QuantityAggregation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
    /// `<kb>:<path>` of each entry file left out because it could not be parsed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters_applied: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters_dropped: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_by: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub body_truncated_by_model: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KbTypeSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_machine: Option<StateMachineSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique_while_open: Option<DedupeSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocols: Option<crate::schema::protocols::TypeProtocolsSummary>,
    /// Declarations in effect for the type, with `meta_fields: defaults` expanded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KbOrientSummary {
    pub kb: String,
    pub description: Option<String>,
    pub total_entries: usize,
    pub type_counts: BTreeMap<String, usize>,
    pub epistemic_counts: BTreeMap<String, usize>,
    pub relations: BTreeMap<String, String>,
    pub types: BTreeMap<String, KbTypeSummary>,
    pub context: BTreeMap<String, String>,
    pub orient_profiles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LeftOutItem {
    pub section: String,
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OrientOutcome {
    pub library: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub cold_copy: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub from_index: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kbs: Vec<KbOrientSummary>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub epistemic_counts: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal_entry: Option<EntryProjection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<LeaseRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sections: BTreeMap<String, Vec<EntryHit>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOutItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
    /// Set when other machines cannot see a lease in this reply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InitOutcome {
    pub library: String,
    pub kb: String,
    pub path: String,
    pub template: InitTemplate,
    pub types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NeighborEdge {
    pub direction: String,
    pub relation: String,
    pub kb: String,
    pub id: String,
    pub title: Option<String>,
    pub resolved: bool,
    pub epistemic_state: Option<EpistemicState>,
    #[serde(default = "default_hop")]
    pub hop: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_kbs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NeighborsOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub edges: Vec<NeighborEdge>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SectionOutcome {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub selector: String,
    pub start_line: usize,
    pub end_line: usize,
    pub content_hash: String,
    pub value_hash: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub records: Vec<MetaRecordWithStatus>,
    pub epistemic: EpistemicSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackOutcome {
    pub path: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SyncOutcome {
    pub library: String,
    pub kbs_synced: Vec<String>,
    pub files_indexed: usize,
    pub files_removed: usize,
    #[serde(default)]
    pub entries_embedded: usize,
    #[serde(default)]
    pub chunks_embedded: usize,
    #[serde(default)]
    pub chunks_skipped: usize,
    #[serde(default)]
    pub chunks_pruned: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RareFieldReport {
    pub kb: String,
    pub entry_type: String,
    pub field: String,
    pub count: usize,
}

/// Record of an id-less file whose pinned ID differs from its ADR-0042 path-derived ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PinIdChange {
    pub kb: String,
    pub path: String,
    pub derived_id: String,
    pub pinned_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MigrateOutcome {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    pub dry_run: bool,
    pub in_place: bool,
    /// True when pre-flight `--pin-ids` mode ran.
    #[serde(default)]
    pub pin_ids: bool,
    /// Number of files whose missing `id:` line was newly pinned.
    #[serde(default)]
    pub ids_pinned: usize,
    /// Number of files whose pre-existing `id:` was preserved untouched.
    #[serde(default)]
    pub ids_preserved: usize,
    /// Number of entries whose `type:` frontmatter field was rewritten via `--normalize-types` or `--type-map`.
    #[serde(default)]
    pub types_normalized: usize,
    /// True when `--qualify-cross-kb-links` pass ran.
    #[serde(default)]
    pub qualify_cross_kb_links: bool,
    /// Number of bare `[[slug]]` wikilinks rewritten to `[[target-kb:slug]]`.
    #[serde(default)]
    pub links_qualified: usize,
    /// Number of bare `[[slug]]` wikilinks left untouched due to matching multiple sibling KBs.
    #[serde(default)]
    pub links_ambiguous_skipped: usize,
    /// Number of bare `[[slug]]` wikilinks left untouched because target was absent across the library.
    #[serde(default)]
    pub links_missing_skipped: usize,
    /// Per-link details for bare wikilinks rewritten under `--qualify-cross-kb-links`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualified_links: Vec<QualifiedLinkDetail>,
    /// Per-field totals of declared frontmatter fields/sub-keys moved to `.kb/meta/*.jsonl`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moved_fields: BTreeMap<String, usize>,
    /// Per-KB, per-field totals of declared frontmatter fields/sub-keys moved to `.kb/meta/*.jsonl`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_kb_moved_fields: BTreeMap<String, BTreeMap<String, usize>>,
    /// Fields declared in synthesized `kb.yaml` from fewer than 3 entries of their type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rare_fields: Vec<RareFieldReport>,
    #[serde(default)]
    pub kbs_migrated: Vec<String>,
    pub files_scanned: usize,
    pub entries_migrated: usize,
    pub frontmatter_bytes_before: usize,
    pub frontmatter_bytes_after: usize,
    pub meta_records_written: usize,
    pub tier3_downgrades: usize,
    pub yaml_aliases_resolved: usize,
    pub relations_normalized: usize,
    pub out_of_scope_links: usize,
    /// Deterministic unified diffs generated under `--pin-ids --dry-run`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<String>,
    /// Files whose pinned ID differs from their ADR-0042 path-derived ID.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id_changes: Vec<PinIdChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HealthOutcome {
    pub library: String,
    pub cache_db_path: String,
    pub total_entries: usize,
    pub kbs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SchemaKbDetail {
    pub kb: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub storage: StorageKind,
    #[serde(default)]
    pub retention: RetentionPolicy,
    pub relations: BTreeMap<String, String>,
    pub types: BTreeMap<String, KbTypeSummary>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orient_profiles: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub orient_profile_details: BTreeMap<String, OrientProfileSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_meta_fields: Vec<crate::meta::decl_tolerant::RefusedMetaDecl>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SchemaOutcome {
    pub library: String,
    pub kbs: Vec<SchemaKbDetail>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum Outcome {
    Init(InitOutcome),
    Orient(Box<OrientOutcome>),
    Query(Box<QueryOutcome>),
    Entry(Box<EntryProjection>),
    Entries(Vec<EntryProjection>),
    Section(SectionOutcome),
    Write(WriteOutcome),
    Meta(MetaOutcome),
    Claims(ClaimsOutcome),
    MetaStaleDiff(MetaStaleDiffOutcome),
    MetaInline(MetaInlineOutcome),
    Neighbors(NeighborsOutcome),
    Schema(SchemaOutcome),
    Lint(LintOutcome),
    Feedback(FeedbackOutcome),
    QueueBoard(QueueBoardOutcome),
    QueueReady(QueueReadyOutcome),
    QueueCheckReady(QueueCheckReadyOutcome),
    QueueReviewQueue(QueueReviewQueueOutcome),
    QueueOldest(QueueOldestOutcome),
    QueueRetestDue(QueueRetestDueOutcome),
    QueueAsks(QueueAsksOutcome),
    QueuePullNext(QueuePullNextOutcome),
    QueueReview(QueueReviewOutcome),
    Lease(crate::queue::LeaseOutcome),
    QueuePulse(QueuePulseOutcome),
    Commit(CommitOutcome),
    ArtifactAttach(ArtifactAttachOutcome),
    ArtifactVerify(ArtifactVerifyOutcome),
    ArtifactSlice(ArtifactSliceOutcome),
    Migrate(MigrateOutcome),
    CacheGc(CacheGcOutcome),
    Sync(SyncOutcome),
    Health(HealthOutcome),
}

impl Outcome {
    pub fn unreadable_kbs(&self) -> &[UnreadableKb] {
        match self {
            Self::Orient(o) => &o.unreadable_kbs,
            Self::Query(q) => &q.unreadable_kbs,
            Self::Lint(l) => &l.unreadable_kbs,
            Self::Health(h) => &h.unreadable_kbs,
            Self::Init(_)
            | Self::Entry(_)
            | Self::Entries(_)
            | Self::Section(_)
            | Self::Write(_)
            | Self::Meta(_)
            | Self::Claims(_)
            | Self::MetaStaleDiff(_)
            | Self::MetaInline(_)
            | Self::Neighbors(_)
            | Self::Schema(_)
            | Self::Feedback(_)
            | Self::QueueBoard(_)
            | Self::QueueReady(_)
            | Self::QueueCheckReady(_)
            | Self::QueueReviewQueue(_)
            | Self::QueueOldest(_)
            | Self::QueueRetestDue(_)
            | Self::QueueAsks(_)
            | Self::QueuePullNext(_)
            | Self::QueueReview(_)
            | Self::Lease(_)
            | Self::QueuePulse(_)
            | Self::Commit(_)
            | Self::ArtifactAttach(_)
            | Self::ArtifactVerify(_)
            | Self::ArtifactSlice(_)
            | Self::Migrate(_)
            | Self::CacheGc(_)
            | Self::Sync(_) => &[],
        }
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::Init(_) => "init",
            Self::Orient(_) => "orient",
            Self::Query(_) => "query",
            Self::Entry(_) => "entry",
            Self::Entries(_) => "entries",
            Self::Section(_) => "section",
            Self::Write(_) => "write",
            Self::Meta(_) => "meta",
            Self::Claims(_) => "claims",
            Self::MetaStaleDiff(_) => "meta_stale_diff",
            Self::MetaInline(_) => "meta_inline",
            Self::Neighbors(_) => "neighbors",
            Self::Schema(_) => "schema",
            Self::Lint(_) => "lint",
            Self::Feedback(_) => "feedback",
            Self::QueueBoard(_) => "queue_board",
            Self::QueueReady(_) => "queue_ready",
            Self::QueueCheckReady(_) => "queue_check_ready",
            Self::QueueReviewQueue(_) => "queue_review_queue",
            Self::QueueOldest(_) => "queue_oldest",
            Self::QueueRetestDue(_) => "queue_retest_due",
            Self::QueueAsks(_) => "queue_asks",
            Self::QueuePullNext(_) => "queue_pull_next",
            Self::QueueReview(_) => "queue_review",
            Self::Lease(_) => "lease",
            Self::QueuePulse(_) => "queue_pulse",
            Self::Commit(_) => "commit",
            Self::ArtifactAttach(_) => "artifact_attach",
            Self::ArtifactVerify(_) => "artifact_verify",
            Self::ArtifactSlice(_) => "artifact_slice",
            Self::Migrate(_) => "migrate",
            Self::CacheGc(_) => "cache_gc",
            Self::Sync(_) => "sync",
            Self::Health(_) => "health",
        }
    }

    pub fn from_tagged_value(kind: &str, value: serde_json::Value) -> Result<Self, FesError> {
        fn dec<T: serde::de::DeserializeOwned>(
            kind: &str,
            value: serde_json::Value,
            wrap: fn(T) -> Outcome,
        ) -> Result<Outcome, FesError> {
            serde_json::from_value(value).map(wrap).map_err(|err| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    format!("failed decoding outcome '{kind}': {err}"),
                )
            })
        }
        match kind {
            "init" => dec(kind, value, Self::Init),
            "orient" => dec(kind, value, |o| Self::Orient(Box::new(o))),
            "query" => dec(kind, value, |q| Self::Query(Box::new(q))),
            "entry" => dec(kind, value, |e| Self::Entry(Box::new(e))),
            "entries" => dec(kind, value, Self::Entries),
            "section" => dec(kind, value, Self::Section),
            "write" => dec(kind, value, Self::Write),
            "meta" => dec(kind, value, Self::Meta),
            "claims" => dec(kind, value, Self::Claims),
            "meta_stale_diff" => dec(kind, value, Self::MetaStaleDiff),
            "meta_inline" => dec(kind, value, Self::MetaInline),
            "neighbors" => dec(kind, value, Self::Neighbors),
            "schema" => dec(kind, value, Self::Schema),
            "lint" => dec(kind, value, Self::Lint),
            "feedback" => dec(kind, value, Self::Feedback),
            "queue_board" => dec(kind, value, Self::QueueBoard),
            "queue_ready" => dec(kind, value, Self::QueueReady),
            "queue_check_ready" => dec(kind, value, Self::QueueCheckReady),
            "queue_review_queue" => dec(kind, value, Self::QueueReviewQueue),
            "queue_oldest" => dec(kind, value, Self::QueueOldest),
            "queue_retest_due" => dec(kind, value, Self::QueueRetestDue),
            "queue_asks" => dec(kind, value, Self::QueueAsks),
            "queue_pull_next" => dec(kind, value, Self::QueuePullNext),
            "queue_review" => dec(kind, value, Self::QueueReview),
            "lease" => dec(kind, value, Self::Lease),
            "queue_pulse" => dec(kind, value, Self::QueuePulse),
            "commit" => dec(kind, value, Self::Commit),
            "artifact_attach" => dec(kind, value, Self::ArtifactAttach),
            "artifact_verify" => dec(kind, value, Self::ArtifactVerify),
            "artifact_slice" => dec(kind, value, Self::ArtifactSlice),
            "migrate" => dec(kind, value, Self::Migrate),
            "cache_gc" => dec(kind, value, Self::CacheGc),
            "sync" => dec(kind, value, Self::Sync),
            "health" => dec(kind, value, Self::Health),
            _ => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown outcome kind '{kind}'"),
            )),
        }
    }
}
