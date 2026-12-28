//! `FesError`, the error every surface returns: a code, a message, whether a retry can help, and
//! optional details such as suggestions and field violations. Each code maps to an exit category.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;

/// The error codes every surface returns: the CLI, the HTTP API and MCP use the same set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    NotFound,
    Ambiguous,
    DuplicateId,
    ValidationFailed,
    TransitionDenied,
    Conflict,
    TruncatedReadWriteRefused,
    MetaItemUnmatched,
    UnsafeYamlConstruct,
    SchemaMismatch,
    LibraryTrustViolation,
    OutsideKbRoot,
    KbNotFound,
    ProtocolNotBound,
    LeaseHeld,
    PermissionDenied,
    InvalidArgument,
    IoError,
    IndexError,
}

/// Process exit-code classification (ADR-0003 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCategory {
    DomainRefusal,
    UsageError,
    OperationalError,
    ClaimRaceLost,
}

impl ExitCategory {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::DomainRefusal => 1,
            Self::UsageError => 2,
            Self::OperationalError => 3,
            Self::ClaimRaceLost => 4,
        }
    }
}

impl ErrorCode {
    /// Exhaustive wire name in `SCREAMING_SNAKE_CASE` matching JSON serialization.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotFound => "NOT_FOUND",
            Self::Ambiguous => "AMBIGUOUS",
            Self::DuplicateId => "DUPLICATE_ID",
            Self::ValidationFailed => "VALIDATION_FAILED",
            Self::TransitionDenied => "TRANSITION_DENIED",
            Self::Conflict => "CONFLICT",
            Self::TruncatedReadWriteRefused => "TRUNCATED_READ_WRITE_REFUSED",
            Self::MetaItemUnmatched => "META_ITEM_UNMATCHED",
            Self::UnsafeYamlConstruct => "UNSAFE_YAML_CONSTRUCT",
            Self::SchemaMismatch => "SCHEMA_MISMATCH",
            Self::LibraryTrustViolation => "LIBRARY_TRUST_VIOLATION",
            Self::OutsideKbRoot => "OUTSIDE_KB_ROOT",
            Self::KbNotFound => "KB_NOT_FOUND",
            Self::ProtocolNotBound => "PROTOCOL_NOT_BOUND",
            Self::LeaseHeld => "LEASE_HELD",
            Self::PermissionDenied => "PERMISSION_DENIED",
            Self::InvalidArgument => "INVALID_ARGUMENT",
            Self::IoError => "IO_ERROR",
            Self::IndexError => "INDEX_ERROR",
        }
    }

    /// Exhaustive mapping without wildcard arms (ADR-0006 §2).
    pub fn exit_category(self) -> ExitCategory {
        match self {
            Self::NotFound
            | Self::Ambiguous
            | Self::DuplicateId
            | Self::ValidationFailed
            | Self::TransitionDenied
            | Self::Conflict
            | Self::TruncatedReadWriteRefused
            | Self::MetaItemUnmatched
            | Self::UnsafeYamlConstruct
            | Self::SchemaMismatch
            | Self::LibraryTrustViolation
            | Self::OutsideKbRoot
            | Self::KbNotFound
            | Self::ProtocolNotBound
            | Self::PermissionDenied => ExitCategory::DomainRefusal,
            Self::InvalidArgument => ExitCategory::UsageError,
            Self::IoError | Self::IndexError => ExitCategory::OperationalError,
            Self::LeaseHeld => ExitCategory::ClaimRaceLost,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FieldViolation {
    pub field: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FesErrorDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub did_you_mean: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_kbs: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<FieldViolation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_body_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_frontmatter_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_behind: Vec<String>,
}

impl FesErrorDetails {
    fn is_empty(&self) -> bool {
        self.suggestion.is_none()
            && self.did_you_mean.is_empty()
            && self.candidate_kbs.is_empty()
            && self.candidate_paths.is_empty()
            && self.violations.is_empty()
            && self.current_hash.is_none()
            && self.current_body_hash.is_none()
            && self.current_frontmatter_hash.is_none()
            && self.left_behind.is_empty()
    }
}

/// Compact, 40-byte stack error carrying boxed recovery details on the cold path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FesError {
    pub code: ErrorCode,
    pub message: String,
    pub retryable: bool,
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    details: Option<Box<FesErrorDetails>>,
}

impl FesError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        let retryable = matches!(code, ErrorCode::Conflict | ErrorCode::LeaseHeld);
        Self {
            code,
            message: message.into(),
            retryable,
            details: None,
        }
    }

    fn details_mut(&mut self) -> &mut FesErrorDetails {
        self.details
            .get_or_insert_with(|| Box::new(FesErrorDetails::default()))
    }

    pub fn suggestion(&self) -> Option<&str> {
        self.details
            .as_deref()
            .and_then(|d| d.suggestion.as_deref())
    }

    pub fn did_you_mean(&self) -> &[String] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.did_you_mean.as_slice())
    }

    pub fn candidate_kbs(&self) -> &[String] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.candidate_kbs.as_slice())
    }

    pub fn candidate_paths(&self) -> &[String] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.candidate_paths.as_slice())
    }

    pub fn violations(&self) -> &[FieldViolation] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.violations.as_slice())
    }

    pub fn current_hash(&self) -> Option<&str> {
        self.details
            .as_deref()
            .and_then(|d| d.current_hash.as_deref())
    }

    pub fn current_body_hash(&self) -> Option<&str> {
        self.details
            .as_deref()
            .and_then(|d| d.current_body_hash.as_deref())
    }

    pub fn current_frontmatter_hash(&self) -> Option<&str> {
        self.details
            .as_deref()
            .and_then(|d| d.current_frontmatter_hash.as_deref())
    }

    pub fn left_behind(&self) -> &[String] {
        self.details
            .as_deref()
            .map_or(&[], |d| d.left_behind.as_slice())
    }

    pub fn with_retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn with_suggestion(mut self, suggestion: impl Into<String>) -> Self {
        self.details_mut().suggestion = Some(suggestion.into());
        self
    }

    pub fn with_did_you_mean(mut self, candidates: Vec<String>) -> Self {
        if !candidates.is_empty() {
            self.details_mut().did_you_mean = candidates;
        }
        self
    }

    pub fn with_candidate_kbs(mut self, kbs: Vec<String>) -> Self {
        if !kbs.is_empty() {
            self.details_mut().candidate_kbs = kbs;
        }
        self
    }

    pub fn with_candidate_paths(mut self, paths: Vec<String>) -> Self {
        if !paths.is_empty() {
            self.details_mut().candidate_paths = paths;
        }
        self
    }

    pub fn with_violation(mut self, violation: FieldViolation) -> Self {
        self.details_mut().violations.push(violation);
        if self
            .details
            .as_deref()
            .is_some_and(FesErrorDetails::is_empty)
        {
            self.details = None;
        }
        self
    }

    pub fn with_conflict_hashes(
        mut self,
        current_hash: impl Into<String>,
        current_body_hash: impl Into<String>,
        current_frontmatter_hash: impl Into<String>,
    ) -> Self {
        let details = self.details_mut();
        details.current_hash = Some(current_hash.into());
        details.current_body_hash = Some(current_body_hash.into());
        details.current_frontmatter_hash = Some(current_frontmatter_hash.into());
        self
    }

    pub fn with_left_behind(mut self, items: Vec<String>) -> Self {
        if !items.is_empty() {
            self.details_mut().left_behind = items;
        }
        self
    }
}

impl fmt::Display for FesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{:?}] {}", self.code, self.message)?;
        if let Some(suggestion) = self.suggestion() {
            write!(f, " ({suggestion})")?;
        }
        Ok(())
    }
}

impl std::error::Error for FesError {}
