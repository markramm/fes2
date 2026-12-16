use crate::meta::{MetaRecord, VerificationStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Computed truth-functional epistemic health of an entry across anchors and graph premises.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpistemicState {
    /// Explicitly marked refuted/retracted/rejected in frontmatter status.
    Refuted,
    /// Has at least one active incoming `contradicts` edge or unresolved `challenge` record.
    Contested,
    /// One or more hash-anchored `verification` records on this entry are stale against disk bytes.
    Stale,
    /// This entry's own bytes are clean, but a transitive `depends_on` premise is refuted, contested, or stale.
    Compromised,
    /// At least one fresh hash-anchored `verification` and zero stale/contested/compromised signals.
    Verified,
    /// Corroborated by incoming `supports` links or negative `sweep` coverage, with zero conflicts.
    Supported,
    /// Default state for notes/hypotheses with no verifications, supports, or conflicts yet.
    Unverified,
}

impl EpistemicState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Refuted => "refuted",
            Self::Contested => "contested",
            Self::Stale => "stale",
            Self::Compromised => "compromised",
            Self::Verified => "verified",
            Self::Supported => "supported",
            Self::Unverified => "unverified",
        }
    }
}

impl std::fmt::Display for EpistemicState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompromisedDep {
    pub kb: String,
    pub id: String,
    pub state: EpistemicState,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpistemicSummary {
    pub state: EpistemicState,
    pub verified_anchors: usize,
    pub stale_anchors: usize,
    pub negative_sweeps: usize,
    pub open_challenges: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supported_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contradicted_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compromised_premises: Vec<CompromisedDep>,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchVerdict {
    Strong,
    Weak,
    None,
    Filtered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpanInfo {
    pub kind: String,
    pub selector: String,
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryProjection {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub title: String,
    pub entry_type: String,
    pub path: String,
    pub content_hash: String,
    pub frontmatter_lines: (usize, usize),
    pub body_lines: (usize, usize),
    pub fields: BTreeMap<String, serde_json::Value>,
    pub epistemic: EpistemicSummary,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spans: Vec<SpanInfo>,
    pub body: String,
    pub body_truncated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub meta_tail: Vec<MetaRecordWithStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaRecordWithStatus {
    pub record: MetaRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_status: Option<VerificationStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FacetBucket {
    pub value: String,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KbTypeSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOutItem {
    pub section: String,
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrientOutcome {
    pub library: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kbs: Vec<KbOrientSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focal_entry: Option<EntryProjection>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sections: BTreeMap<String, Vec<EntryHit>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<LeftOutItem>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InitOutcome {
    pub library: String,
    pub kb: String,
    pub path: String,
    pub template: InitTemplate,
    pub types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteOutcome {
    pub library: String,
    pub entry_ref: String,
    pub kb: String,
    pub id: String,
    pub path: String,
    pub content_hash: String,
    pub dry_run: bool,
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    pub epistemic_state: EpistemicState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeighborEdge {
    pub direction: String,
    pub relation: String,
    pub kb: String,
    pub id: String,
    pub title: Option<String>,
    pub resolved: bool,
    pub epistemic_state: Option<EpistemicState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeighborsOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub edges: Vec<NeighborEdge>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintFinding {
    pub kb: String,
    pub id: Option<String>,
    pub path: String,
    pub severity: LintSeverity,
    pub rule: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LintOutcome {
    pub library: String,
    pub checked_entries: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub findings: Vec<LintFinding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub records: Vec<MetaRecordWithStatus>,
    pub epistemic: EpistemicSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackOutcome {
    pub path: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncOutcome {
    pub library: String,
    pub kbs_synced: Vec<String>,
    pub files_indexed: usize,
    pub files_removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthOutcome {
    pub library: String,
    pub cache_db_path: String,
    pub total_entries: usize,
    pub kbs: Vec<String>,
}

use crate::meta::MetaKind;

#[derive(Debug, Clone)]
pub struct InitRequest {
    pub dir: std::path::PathBuf,
    pub name: Option<String>,
    pub template: InitTemplate,
}

#[derive(Debug, Clone)]
pub struct OrientRequest {
    pub kb: Option<String>,
    pub profile: Option<String>,
    pub id: Option<String>,
    pub budget_words: Option<usize>,
}

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone)]
pub struct GetRequest {
    pub kb: Option<String>,
    pub id: String,
    pub max_body_lines: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct SectionRequest {
    pub kb: Option<String>,
    pub id: String,
    pub heading: Option<String>,
    pub block: Option<String>,
}

#[derive(Debug, Clone)]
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

#[derive(Debug, Clone)]
pub struct PatchRequest {
    pub kb: Option<String>,
    pub id: String,
    pub expect_hash: Option<String>,
    pub reason: Option<String>,
    pub ops: Vec<PatchOp>,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct MoveRequest {
    pub kb: Option<String>,
    pub id: String,
    pub new_rel_path: String,
}

#[derive(Debug, Clone)]
pub struct DeleteRequest {
    pub kb: Option<String>,
    pub id: String,
    pub expect_hash: Option<String>,
}

#[derive(Debug, Clone)]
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
    pub note: String,
}

#[derive(Debug, Clone)]
pub struct MetaListRequest {
    pub kb: Option<String>,
    pub id: String,
    pub kind: Option<MetaKind>,
}

#[derive(Debug, Clone)]
pub struct NeighborsRequest {
    pub kb: Option<String>,
    pub id: String,
}

#[derive(Debug, Clone)]
pub struct LintRequest {
    pub kb: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FeedbackRequest {
    pub dir: std::path::PathBuf,
    pub slug: String,
    pub persona: String,
    pub command_context: String,
    pub friction: String,
    pub worked_well: Option<String>,
}

#[derive(Debug, Clone)]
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
    MetaList(MetaListRequest),
    Neighbors(NeighborsRequest),
    Lint(LintRequest),
    Feedback(FeedbackRequest),
    Sync { kb: Option<String> },
    Health,
}

#[derive(Debug, Clone, Serialize)]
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
    Neighbors(NeighborsOutcome),
    Lint(LintOutcome),
    Feedback(FeedbackOutcome),
    Sync(SyncOutcome),
    Health(HealthOutcome),
}

#[cfg(test)]
mod tests {
    use super::EpistemicState;

    #[test]
    fn epistemic_state_as_str_matches_serde_snake_case() {
        let all = [
            EpistemicState::Refuted,
            EpistemicState::Contested,
            EpistemicState::Stale,
            EpistemicState::Compromised,
            EpistemicState::Verified,
            EpistemicState::Supported,
            EpistemicState::Unverified,
        ];
        for state in all {
            let serialized = serde_json::to_value(state).unwrap();
            assert_eq!(serialized.as_str(), Some(state.as_str()));
            assert_eq!(state.to_string(), state.as_str());
        }
    }
}
