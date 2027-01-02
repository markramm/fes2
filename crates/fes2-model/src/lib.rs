//! The types every FeS2 crate shares: requests and outcomes on the wire, the `kb.yaml` schema,
//! meta records, entry ids, errors, and the YAML and JSON canonicalisation used for hashing.
//!
//! It depends on no other FeS2 crate and does no SQLite, Git or network I/O. The one place it
//! touches the filesystem is `safe_fs`, which opens files without following symlinks; it lives
//! here because this is the only crate the engine, the index and the surfaces all depend on.
//!
//! Modules, by what they describe:
//!
//! - The wire: `request` (what a surface asks), `outcome` (what it gets back), `error`.
//! - A KB's declaration: `schema` (`kb.yaml`), `protocol_bindings`, `templates`, `registry`.
//! - Entries and what hangs off them: `id`, `entry_key`, `meta`, `artifact`, `claims`, `epistemic`.
//! - Work: `queue`, `lease`, `authz`.
//! - Queries: `where_clause`, `glob`, `param_bounds`.
//! - Text formats: `yaml`, `yaml12`, `jcs`, `json_schema`, `sha256`, `version`.
//! - Opening files without following symlinks: `safe_fs`.

pub mod artifact;
pub mod authz;
pub mod changes;
pub mod claims;
pub mod entry_key;
pub mod epistemic;
pub mod error;
pub mod glob;
pub mod id;
mod id_field;
pub mod jcs;
pub mod json_schema;
pub mod lease;
pub mod meta;
pub mod outcome;
pub mod param_bounds;
mod param_validate;
pub mod protocol_bindings;
pub mod queue;
pub mod registry;
pub mod request;
pub mod safe_fs;
pub mod schema;
pub mod sha256;
pub mod templates;
pub mod version;
pub mod where_clause;
pub mod yaml;
pub mod yaml12;

pub use artifact::{
    compute_superseded_layers, normalize_sha256_ref, parse_artifact_manifest_jsonl,
    ArtifactAttachLayerRequest, ArtifactAttachOutcome, ArtifactAttachRequest,
    ArtifactIngestProvisoRequest, ArtifactLayerKind, ArtifactLayerRecord, ArtifactRecordKind,
    ArtifactSliceLocator, ArtifactSliceOutcome, ArtifactSliceRequest, ArtifactStorageLocation,
    ArtifactVerifyIssue, ArtifactVerifyIssueKind, ArtifactVerifyOutcome, ArtifactVerifyRequest,
    SupersededLayerIndex,
};
pub use authz::{Capability, ReadScope, RetentionPolicy, StorageKind};
pub use changes::{
    ChangeRecord, ChangedEntry, ChangesOutcome, ChangesRequest, GitChangesOutcome,
    GitCommitSummary, GitFileChange,
};
pub use claims::{
    is_detail_field, ClaimItem, ClaimVerificationState, ClaimsOutcome, ClaimsRequest,
};
pub use entry_key::EntryKey;
pub use epistemic::{CompromisedDep, EpistemicState, EpistemicSummary, MatchVerdict, SpanInfo};
pub use error::{ErrorCode, ExitCategory, FesError, FieldViolation};
pub use id::{
    decode_direct_meta_filename_str, encode_meta_filename_str, ledger_casefold_key,
    meta_filenames_collide_ci, read_adr0055_ledger_name, split_entry_ref, EntryId, LedgerNameKind,
};
pub use jcs::{
    canonical_json_sha256, compute_entry_content_hash, compute_field_value_hash,
    compute_item_value_hash, jcs_serialize, jcs_sha256_value_hash, parse_yaml_to_jcs_json,
    strip_closed_split_keys,
};
pub use lease::{LeaseRecord, LeaseScope};
pub use meta::decl::{
    closed_split_keys_for_field, default_meta_fields_for_type, fold_canonical_key,
    is_meta_writer_token, is_never_meta_field, parse_and_validate_meta_field_decl,
    parse_and_validate_meta_field_list, MetaFieldDecl, MetaFieldsConfig, CLAIMS_CLOSED_SPLIT_KEYS,
    CONTENT_HASH_EXCLUDED_NEVER_META, DEFAULT_META_FIELDS, DEFAULT_TASK_META_FIELDS,
    META_WRITER_TOKENS, NEVER_META_FIELDS, SOURCES_CLOSED_SPLIT_KEYS,
};
pub use meta::decl_tolerant::{parse_meta_field_list_tolerant, RefusedMetaDecl};
pub use meta::hashed::{
    field_value_hashes, item_hash_with_times_in_utc, item_value_hashes, HashedValue,
};
pub use meta::items::{find_record_item, may_be_about, same_record_item, ItemKeys, RecordItem};
pub use meta::kb_meta::{
    is_inlined_marker, live_meta_records, rebuild_kb_meta, rebuild_kb_meta_with_text,
    records_retired_by_inline, EntryText, KbMetaView,
};
pub use meta::mapping::{mapping_record_data, MappingRecord};
pub use meta::rebuild::{
    active_records_after_delete, extract_item_id, extract_list_item_key, extract_record_item_key,
    extract_source_ref, filter_list_items_for_remove, get_nested_key, insert_nested_key,
    is_delete_boundary_record, is_internal_meta_record, parse_meta_jsonl_bytes_tolerant,
    parse_meta_jsonl_tolerant, rebuild_meta_fields, rebuild_meta_fields_with_text,
    remove_nested_key, value_as_key_str, MetaAttachment, MetaRebuildDiagnostic, ParsedMetaLedger,
    RebuiltMetaFields, SkippedMetaLine,
};
pub use meta::{
    MetaAnchorTarget, MetaIngestProvisoRequest, MetaInlineOutcome, MetaInlineRequest, MetaKind,
    MetaRecord, MetaStaleDiffOutcome, MetaStaleDiffRequest, ProvisoIngestMode, StaleAnchorDiff,
    StaleDiffRecord, VerificationStatus,
};
pub use outcome::{
    BrokenLinkBreakdown, BrokenLinkClassification, CacheGcEntry, CacheGcOutcome, EntryHit,
    EntryOutline, EntryProjection, FacetBucket, FeedbackOutcome, HealthOutcome, InitOutcome,
    KbLintSummary, KbOrientSummary, KbTypeSummary, LeftOutItem, LinkRewriteRecord, LintFinding,
    LintOutcome, LintSeverity, MetaOutcome, MetaRecordWithStatus, MigrateOutcome, NeighborEdge,
    NeighborsOutcome, OrientOutcome, Outcome, OutlineBlockAnchor, OutlineHeading, PinIdChange,
    QualifiedLinkDetail, QuantityAggregation, QueryOutcome, RareFieldReport, SchemaKbDetail,
    SchemaOutcome, SectionOutcome, SyncOutcome, UnreadableKb, WriteOutcome, KNOWN_LINT_RULES,
};
pub use protocol_bindings::{
    BoardBinding, BoardGatesBinding, BoardLaneBinding, ClaimableBinding, ClaimableParseError,
    ConnectiveBinding, ConnectiveEndpoint, ExcludeScalarValue, IdentifiableBinding,
    LocatableBinding, ProtocolBindings, QuantifiableBinding, QuantitySlotBinding,
    SynthesizingBinding, TemporalBinding, VerifiableBinding,
};
pub use queue::workflows::{
    QueueAbsorbRequest, QueueAskItem, QueueAskSpec, QueueAsksOutcome, QueueAsksRequest,
    QueueCheckReadyOutcome, QueueCheckReadyRequest, QueueOldestItem, QueueOldestOutcome,
    QueueOldestRequest, QueueParkRequest, QueueParkedItem, QueuePullNextOutcome,
    QueuePullNextRequest, QueueRetestDueOutcome, QueueRetestDueRequest, QueueReviewOutcome,
    QueueReviewQueueOutcome, QueueReviewQueueRequest, QueueReviewRequest, QueueSubmitRequest,
    QueueUnparkRequest, ReviewVerdict,
};
pub use queue::{
    AuthMode, CommitOutcome, CommitRequest, LeaseOutcome, Principal, PulseEvent, QueueBoardOutcome,
    QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest, QueueItem, QueuePulseOutcome,
    QueuePulseRequest, QueueReadyOutcome, QueueReadyRequest, QueueReleaseRequest,
    QueueTransitionRequest, RpcEnvelope,
};
pub use registry::{
    DiscoveredKbEntry, ImportedKbEntry, KbDiscoverOutcome, KbImportV1Outcome, KbListOutcome,
    KbRegistryWriteOutcome, LibraryDiffOutcome, LibraryKbDrift, LibraryKbInfo, LibraryListOutcome,
    LibraryTrustOutcome, LibraryUntrustOutcome, LibraryWhichOutcome, RegisteredKbEntry,
    RegisteredLibrarySummary, RegistryOutcome, ShadowedLibraryConfig, TrustedLibraryFileInfo,
};
pub use request::{
    CacheGcRequest, CreateRequest, DeleteRequest, FeedbackRequest, GetRequest, InitRequest,
    InitTemplate, LintRequest, MetaAppendRequest, MetaListRequest, MetaResolveRequest,
    MigrateRequest, MoveRequest, NeighborsRequest, OrientRequest, PatchOp, PatchRequest,
    QueryRequest, Request, SchemaRequest, SearchMode, SectionRequest,
};
pub use schema::archive::{validate_archive_roots, ArchiveRootKind, ArchiveRootSpec};
pub use schema::compat::{default_epistemic_role, parse_known_field_type, UnknownFieldType};
pub use schema::pack::PackMetadata;
pub use schema::protocols::{ClaimableProtocolSummary, TypeProtocolsSummary};
pub use schema::search::{
    validate_semantic_min_score, SearchConfig, SemanticSearchConfig, MAX_SEMANTIC_CUTOFF,
    MIN_SEMANTIC_CUTOFF,
};
pub use schema::validate_orient::validate_safe_name;
pub use schema::{
    is_default_settled_status, DedupeSpec, EpistemicPolicySpec, EpistemicRole, FieldItemSpec,
    FieldSpec, FieldType, KbSchema, OrientProfileSpec, OrientSectionSpec, RelationSpec,
    RelationTopology, StateMachineSpec, StateRequirementSpec, TransitionRule, TreeParent, TypeSpec,
    DEFAULT_SETTLED_STATES, UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
pub use templates::render_init_kb_yaml;
pub use version::{
    CURRENT_META_FORMAT_VERSION, DEPRECATION_HEADERS, HTTP_API_VERSION, HTTP_API_VERSION_HEADER,
    INDEX_SCHEMA_VERSION, INDEX_SCHEMA_VERSION_BASE, KB_SCHEMA_VERSION_MAX, KB_SCHEMA_VERSION_MIN,
    LEASE_SCHEMA_VERSION, MCP_PROTOCOL_VERSION, MCP_PROTOCOL_VERSIONS, MCP_STATIC_TOOL_COUNT,
    MCP_TOOL_CONTRACT_VERSION, SUPPORTED_HTTP_API_VERSIONS,
};
pub use where_clause::{WhereClause, WhereOperator};
pub use yaml12::{
    compute_entry_content_value, is_contract_whitespace, parse_yaml12_for_jcs,
    parse_yaml12_for_meta_value, parse_yaml12_frontmatter, trim_contract_body, Yaml12Error,
    Yaml12Refusal, MAX_SAFE_JCS_INT,
};
