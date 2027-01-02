//! Meta records: the append-only notes, reviews and verifications kept beside an entry in `.kb/meta/`.

pub mod decl;
pub(crate) mod decl_tolerant;
pub mod hashed;
pub mod kb_meta;
pub mod ledger;
pub mod mapping;
pub mod rebuild;

use crate::epistemic::EpistemicSummary;
use crate::error::{ErrorCode, FesError};
use crate::id::EntryId;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(v: &bool) -> bool {
    !*v
}

/// Starts the id of a record that `fes` wrote to give again what the one in its `supersedes` gave.
pub const RESTATED_ID_PREFIX: &str = "m-rst-";

/// `true` for a record that gives again what the one in its `supersedes` gave.
pub fn is_restatement(rec: &MetaRecord) -> bool {
    rec.id.starts_with(RESTATED_ID_PREFIX)
}

/// The kinds of append-only record kept in `.kb/meta/<encoded-id>.jsonl`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MetaKind {
    /// Hash-anchored verification of a field, block, heading, or quote against a source.
    Verification,
    /// Negative knowledge / sweep record ("checked scope X with query Y; found N / not present").
    Sweep,
    /// Explicit counter-evidence, flaw, or challenge raised against an entry or anchor.
    Challenge,
    /// Session or workflow pass log entry.
    WorkLog,
    /// What one workflow pass over the entry did.
    PassLog,
    /// Independent review verdict (`approved`, `changes_requested`, `comment`).
    Review,
    /// How a queue or triage step absorbed the entry.
    Absorption,
    /// General human or agent note about the entry.
    Comment,
}

impl MetaKind {
    pub const ALL_NAMES: &'static [&'static str] = &[
        "verification",
        "sweep",
        "challenge",
        "work_log",
        "pass_log",
        "review",
        "absorption",
        "comment",
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verification => "verification",
            Self::Sweep => "sweep",
            Self::Challenge => "challenge",
            Self::WorkLog => "work_log",
            Self::PassLog => "pass_log",
            Self::Review => "review",
            Self::Absorption => "absorption",
            Self::Comment => "comment",
        }
    }

    /// Parses canonical snake_case or CLI kebab-case meta kind strings (e.g. `pass_log`, `pass-log`).
    pub fn parse(raw: &str) -> Result<Self, FesError> {
        match raw.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "verification" => Ok(Self::Verification),
            "sweep" => Ok(Self::Sweep),
            "challenge" => Ok(Self::Challenge),
            "work_log" => Ok(Self::WorkLog),
            "pass_log" => Ok(Self::PassLog),
            "review" => Ok(Self::Review),
            "absorption" => Ok(Self::Absorption),
            "comment" => Ok(Self::Comment),
            _ => Err(FesError::new(
                ErrorCode::InvalidArgument,
                format!("unknown meta kind '{raw}'"),
            )
            .with_did_you_mean(Self::ALL_NAMES.iter().map(|s| (*s).to_owned()).collect())),
        }
    }
}

/// The part of an entry a meta record is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "selector", rename_all = "snake_case")]
pub enum MetaAnchorTarget {
    Entry,
    Field(String),
    Block(String),
    Heading(String),
    Quote,
}

impl MetaAnchorTarget {
    /// Parses compact CLI/JSONL target strings: `"entry"`, `"field:amount"`, `"block:^b1"`, `"heading:scope"`, `"quote"`.
    pub fn parse(raw: &str) -> Result<Self, FesError> {
        if raw == "entry" || raw.is_empty() {
            return Ok(Self::Entry);
        }
        if raw == "quote" {
            return Ok(Self::Quote);
        }
        if let Some(field_name) = raw.strip_prefix("field:") {
            if field_name.is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "field target cannot be empty (expected 'field:<name>')",
                ));
            }
            return Ok(Self::Field(field_name.to_owned()));
        }
        if let Some(block_id) = raw.strip_prefix("block:").or_else(|| raw.strip_prefix('^')) {
            let trimmed = block_id.trim_start_matches('^');
            if trimmed.is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "block target cannot be empty (expected 'block:<^id>' or '^<id>')",
                ));
            }
            return Ok(Self::Block(trimmed.to_owned()));
        }
        if let Some(slug) = raw.strip_prefix("heading:") {
            if slug.is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "heading target cannot be empty (expected 'heading:<slug>' or '#<heading>')",
                ));
            }
            return Ok(Self::Heading(slug.to_owned()));
        }
        if let Some(heading_raw) = raw.strip_prefix('#') {
            if heading_raw.trim().is_empty() {
                return Err(FesError::new(
                    ErrorCode::InvalidArgument,
                    "heading target cannot be empty (expected 'heading:<slug>' or '#<heading>')",
                ));
            }
            return Ok(Self::Heading(EntryId::slugify(heading_raw)));
        }
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid meta target '{raw}'; expected 'entry', 'field:<name>', 'block:<^id>' or '^<id>', 'heading:<slug>' or '#<heading>', or 'quote'"
            ),
        ))
    }

    pub fn to_compact_string(&self) -> String {
        match self {
            Self::Entry => "entry".to_owned(),
            Self::Field(name) => format!("field:{name}"),
            Self::Block(id) => format!("block:^{id}"),
            Self::Heading(slug) => format!("heading:{slug}"),
            Self::Quote => "quote".to_owned(),
        }
    }
}

/// One line in `.kb/meta/<encoded-id>.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaRecord {
    pub id: String,
    pub ts: DateTime<Utc>,
    pub author: String,
    pub kind: MetaKind,
    /// Compact target string (`"entry"`, `"field:<name>"`, `"block:<^id>"`, `"heading:<slug>"`, `"quote"`).
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchored_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub anchored_excerpt_truncated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default)]
    pub resolved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
    pub note: String,
}

impl MetaRecord {
    /// Builds a simple entry-level meta record with optional fields defaulted to `None`/`false`.
    pub fn simple(
        id: String,
        ts: DateTime<Utc>,
        author: String,
        kind: MetaKind,
        note: String,
    ) -> Self {
        Self {
            id,
            ts,
            author,
            kind,
            target: "entry".to_owned(),
            quote: None,
            value_hash: None,
            anchored_excerpt: None,
            anchored_excerpt_truncated: false,
            source_ref: None,
            scope: None,
            verdict: None,
            resolved: false,
            supersedes: None,
            data: BTreeMap::new(),
            note,
        }
    }
}

/// Structured prior-vs-current diff for a stale hash-anchored verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StaleAnchorDiff {
    pub target: String,
    pub prior_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prior_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unified_diff: Option<String>,
    pub reason: String,
}

/// One stale verification record paired with its structured [`StaleAnchorDiff`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StaleDiffRecord {
    pub record_id: String,
    pub author: String,
    pub ts: DateTime<Utc>,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    pub note: String,
    pub diff: StaleAnchorDiff,
}

/// Outcome returned by `meta_stale_diff` / `fes meta stale-diff`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaStaleDiffOutcome {
    pub library: String,
    pub kb: String,
    pub id: String,
    pub stale_count: usize,
    pub diffs: Vec<StaleDiffRecord>,
    pub epistemic: EpistemicSummary,
}

/// Request for `meta_inline` / `fes meta inline` (inverse of declared meta_fields extraction).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MetaInlineRequest {
    #[serde(default)]
    pub kb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

/// Outcome returned by `meta_inline` / `fes meta inline`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MetaInlineOutcome {
    pub library: String,
    pub dry_run: bool,
    #[serde(default)]
    pub kbs_processed: Vec<String>,
    pub entries_scanned: usize,
    pub entries_updated: usize,
    /// Records appended to ledgers: `inlined` markers, and restatements of values not written back.
    #[serde(default)]
    pub meta_records_written: usize,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inlined_fields: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stale_records: Vec<crate::meta::rebuild::MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub orphaned_records: Vec<crate::meta::rebuild::MetaRebuildDiagnostic>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Request for `meta_stale_diff` / `fes meta stale-diff`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetaStaleDiffRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
}

/// Mode for ingesting a structured Proviso JSON payload into `.kb/meta/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProvisoIngestMode {
    Verify,
    Sweep,
}

/// Request for `meta_ingest_proviso` (shared by CLI `--from-proviso` and HTTP `POST /api/v2/rpc`).
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MetaIngestProvisoRequest {
    #[serde(default)]
    pub kb: Option<String>,
    pub id: String,
    pub mode: ProvisoIngestMode,
    pub payload: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excerpt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retest_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VerificationStatus {
    Fresh,
    Stale {
        recorded_hash: String,
        current_hash: Option<String>,
        reason: String,
    },
    Superseded {
        superseded_by: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{MetaAnchorTarget, VerificationStatus};

    #[test]
    fn anchor_target_parses_shorthand_and_long_forms() {
        assert_eq!(
            MetaAnchorTarget::parse("^b1").unwrap(),
            MetaAnchorTarget::Block("b1".to_owned())
        );
        assert_eq!(
            MetaAnchorTarget::parse("block:^b1").unwrap(),
            MetaAnchorTarget::Block("b1".to_owned())
        );
        assert_eq!(
            MetaAnchorTarget::parse("#Scope").unwrap(),
            MetaAnchorTarget::Heading("scope".to_owned())
        );
        assert_eq!(
            MetaAnchorTarget::parse("#Section Two").unwrap(),
            MetaAnchorTarget::Heading("section-two".to_owned())
        );
        assert_eq!(
            MetaAnchorTarget::parse("heading:scope").unwrap(),
            MetaAnchorTarget::Heading("scope".to_owned())
        );
        assert!(MetaAnchorTarget::parse("^").is_err());
        assert!(MetaAnchorTarget::parse("#").is_err());
    }

    #[test]
    fn verification_status_serializes_with_state_tag() {
        let fresh = serde_json::to_value(VerificationStatus::Fresh).unwrap();
        assert_eq!(fresh["state"], "fresh");
        let stale = serde_json::to_value(VerificationStatus::Stale {
            recorded_hash: "blake3:a".to_owned(),
            current_hash: Some("blake3:b".to_owned()),
            reason: "changed".to_owned(),
        })
        .unwrap();
        assert_eq!(stale["state"], "stale");
        assert_eq!(stale["recorded_hash"], "blake3:a");
    }

    #[test]
    fn meta_record_excerpt_fields_are_backwards_compatible_and_compact() {
        let legacy_json = r#"{"id":"m-1","ts":"2026-01-01T00:00:00Z","author":"a","kind":"verification","target":"entry","value_hash":"blake3:abc","note":"ok"}"#;
        let rec: super::MetaRecord = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(rec.anchored_excerpt, None);
        assert!(!rec.anchored_excerpt_truncated);
        let serialized = serde_json::to_value(&rec).unwrap();
        assert!(serialized.get("anchored_excerpt").is_none());
        assert!(serialized.get("anchored_excerpt_truncated").is_none());
    }
}
