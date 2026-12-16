//! Pure domain types, `kb.yaml` v2 schema specs, epistemic status projections,
//! persona request/outcome envelopes, and canonical `FesError` definitions.
//!
//! Leaf crate of the FeS2 DAG: zero filesystem, SQLite, Git, or network I/O.

pub mod error;
pub mod id;
pub mod interface;
pub mod meta;
pub mod schema;
pub mod templates;

pub use error::{ErrorCode, ExitCategory, FesError, FieldViolation};
pub use id::{split_entry_ref, EntryId};
pub use interface::{
    CompromisedDep, CreateRequest, DeleteRequest, EntryHit, EntryProjection, EpistemicState,
    EpistemicSummary, FacetBucket, FeedbackOutcome, FeedbackRequest, GetRequest, HealthOutcome,
    InitOutcome, InitRequest, InitTemplate, KbOrientSummary, KbTypeSummary, LeftOutItem,
    LintFinding, LintOutcome, LintRequest, LintSeverity, MatchVerdict, MetaAppendRequest,
    MetaListRequest, MetaOutcome, MetaRecordWithStatus, MoveRequest, NeighborEdge,
    NeighborsOutcome, NeighborsRequest, OrientOutcome, OrientRequest, Outcome, PatchOp,
    PatchRequest, QueryOutcome, QueryRequest, Request, SectionOutcome, SectionRequest, SpanInfo,
    SyncOutcome, WriteOutcome,
};
pub use meta::{MetaAnchorTarget, MetaKind, MetaRecord, VerificationStatus};
pub use schema::{
    EpistemicRole, FieldItemSpec, FieldSpec, FieldType, KbSchema, OrientProfileSpec,
    OrientSectionSpec, RelationSpec, StateMachineSpec, TransitionRule, TypeSpec,
    UNIVERSAL_OPTIONAL_FIELDS, UNIVERSAL_REQUIRED_FIELDS,
};
pub use templates::render_init_kb_yaml;
