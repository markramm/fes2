use crate::error::{ErrorCode, FesError};
use crate::id::EntryId;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Append-only record types stored in `.kb/meta/<encoded-id>.jsonl` (ADR-0001 §4).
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
    /// Structured workflow pass telemetry record (ADR-0001 §4).
    PassLog,
    /// Independent review verdict (`approved`, `changes_requested`, `comment`).
    Review,
    /// Queue or triage absorption outcome record (ADR-0001 §4).
    Absorption,
    /// General human or agent note about the entry.
    Comment,
}

impl MetaKind {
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
}

/// Content anchor target inside an `.md` entry (ADR-0001 §4).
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
}
