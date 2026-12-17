//! Pure domain types, `kb.yaml` v2 schema specs, epistemic status projections,
//! persona request/outcome envelopes, and canonical `FesError` definitions.
//!
//! Leaf crate of the FeS2 DAG: zero filesystem, SQLite, Git, or network I/O.

pub mod artifact;
pub mod authz;
pub mod epistemic;
pub mod error;
pub mod glob;
pub mod id;
pub mod json_schema;
pub mod meta;
pub mod outcome;
mod outcome_lint;
mod outcome_write;
pub mod param_bounds;
mod param_validate;
pub mod queue;
pub mod queue_workflows;
pub mod registry;
pub mod request;
mod request_types;
pub mod schema;
pub mod schema_archive;
pub mod schema_compat;
mod schema_validate;
mod schema_validate_claimable;
mod schema_validate_orient;
pub mod templates;
mod templates_vibecheck;
pub mod version;
pub mod where_clause;

pub use artifact::{
    compute_superseded_layers, normalize_sha256_ref, parse_artifact_manifest_jsonl,
    ArtifactAttachLayerRequest, ArtifactAttachOutcome, ArtifactAttachRequest,
    ArtifactIngestProvisoRequest, ArtifactLayerKind, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactSliceLocator, ArtifactSliceOutcome, ArtifactSliceRequest, ArtifactStorageLocation,
    ArtifactVerifyIssue, ArtifactVerifyIssueKind, ArtifactVerifyOutcome, ArtifactVerifyRequest,
    SupersededLayerIndex,
};
pub use authz::{Capability, ReadScope, RetentionPolicy, StorageKind};
pub use epistemic::{CompromisedDep, EpistemicState, EpistemicSummary, MatchVerdict, SpanInfo};
pub use error::{ErrorCode, ExitCategory, FesError, FieldViolation};
pub use id::{split_entry_ref, EntryId};
pub use meta::{
    MetaAnchorTarget, MetaIngestProvisoRequest, MetaKind, MetaRecord, MetaStaleDiffOutcome,
    MetaStaleDiffRequest, ProvisoIngestMode, StaleAnchorDiff, StaleDiffRecord, VerificationStatus,
};
pub use outcome::{
    BrokenLinkBreakdown, BrokenLinkClassification, CacheGcEntry, CacheGcOutcome, EntryHit,
    EntryProjection, FacetBucket, FeedbackOutcome, HealthOutcome, InitOutcome, KbLintSummary,
    KbOrientSummary, KbTypeSummary, LeftOutItem, LintFinding, LintOutcome, LintSeverity,
    MetaOutcome, MetaRecordWithStatus, MigrateOutcome, NeighborEdge, NeighborsOutcome,
    OrientOutcome, Outcome, PinIdChange, QualifiedLinkDetail, QuantityAggregation, QueryOutcome,
    SchemaKbDetail, SchemaOutcome, SectionOutcome, SyncOutcome, UnreadableKb, WriteOutcome,
    KNOWN_LINT_RULES,
};
pub use queue::{
    AuthMode, CommitOutcome, CommitRequest, LeaseOutcome, LeaseRecord, Principal, PulseEvent,
    QueueBoardOutcome, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueItem,
    QueuePulseOutcome, QueuePulseRequest, QueueReadyOutcome, QueueReadyRequest,
    QueueReleaseRequest, QueueTransitionRequest, RpcEnvelope,
};
pub use queue_workflows::{
    QueueAbsorbRequest, QueueAskItem, QueueAskSpec, QueueAsksOutcome, QueueAsksRequest,
    QueueCheckReadyOutcome, QueueCheckReadyRequest, QueueOldestItem, QueueOldestOutcome,
    QueueOldestRequest, QueueParkRequest, QueueParkedItem, QueuePullNextOutcome,
    QueuePullNextRequest, QueueRetestDueOutcome, QueueRetestDueRequest, QueueReviewOutcome,
    QueueReviewQueueOutcome, QueueReviewQueueRequest, QueueReviewRequest, QueueSubmitRequest,
    ReviewVerdict,
};
pub use registry::{
    DiscoveredKbEntry, ImportedKbEntry, KbDiscoverOutcome, KbImportV1Outcome, KbListOutcome,
    KbRegistryWriteOutcome, LibraryTrustOutcome, RegisteredKbEntry, RegistryOutcome,
};
pub use request::{
    CacheGcRequest, CreateRequest, DeleteRequest, FeedbackRequest, GetRequest, InitRequest,
    InitTemplate, LintRequest, MetaAppendRequest, MetaListRequest, MetaResolveRequest,
    MigrateRequest, MoveRequest, NeighborsRequest, OrientRequest, PatchOp, PatchRequest,
    PinIdStrategy, QueryRequest, Request, SchemaRequest, SearchMode, SectionRequest,
};
pub use schema::{
    is_default_settled_status, DedupeSpec, EpistemicPolicySpec, EpistemicRole, FieldItemSpec,
    FieldSpec, FieldType, KbSchema, OrientProfileSpec, OrientSectionSpec, RelationSpec,
    RelationTopology, StateMachineSpec, StateRequirementSpec, TransitionRule, TreeParent, TypeSpec,
    DEFAULT_SETTLED_STATES, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
pub use schema_archive::{validate_archive_roots, ArchiveRootKind, ArchiveRootSpec};
pub use schema_compat::{default_epistemic_role, parse_known_field_type, UnknownFieldType};
pub use schema_validate_orient::validate_safe_name;
pub use templates::render_init_kb_yaml;
pub use version::{
    CURRENT_META_FORMAT_VERSION, DEPRECATION_HEADERS, HTTP_API_VERSION, HTTP_API_VERSION_HEADER,
    INDEX_SCHEMA_VERSION, INDEX_SCHEMA_VERSION_BASE, KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
    LEASE_SCHEMA_VERSION, MCP_PROTOCOL_VERSION, MCP_STATIC_TOOL_COUNT, MCP_TOOL_CONTRACT_VERSION,
    SUPPORTED_HTTP_API_VERSIONS,
};
pub use where_clause::{WhereClause, WhereOperator};
