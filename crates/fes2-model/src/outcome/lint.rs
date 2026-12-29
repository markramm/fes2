//! What `lint` returns: findings with a severity and rule, counts per KB, and broken links
//! counted by cause.

use crate::error::FesError;
use crate::outcome::UnreadableKb;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

fn is_false(v: &bool) -> bool {
    !*v
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LintSeverity {
    Error,
    Warning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BrokenLinkClassification {
    Missing,
    UnqualifiedCrossKb,
    AmbiguousCrossKb,
}

impl BrokenLinkClassification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::UnqualifiedCrossKb => "unqualified_cross_kb",
            Self::AmbiguousCrossKb => "ambiguous_cross_kb",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BrokenLinkBreakdown {
    pub total: usize,
    pub missing: usize,
    pub unqualified_cross_kb: usize,
    pub ambiguous_cross_kb: usize,
}

impl BrokenLinkBreakdown {
    pub fn record(&mut self, classification: BrokenLinkClassification) {
        self.total += 1;
        match classification {
            BrokenLinkClassification::Missing => self.missing += 1,
            BrokenLinkClassification::UnqualifiedCrossKb => self.unqualified_cross_kb += 1,
            BrokenLinkClassification::AmbiguousCrossKb => self.ambiguous_cross_kb += 1,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KbLintSummary {
    pub checked_entries: usize,
    pub error_count: usize,
    pub warning_count: usize,
    #[serde(default)]
    pub broken_links: BrokenLinkBreakdown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LintFinding {
    pub kb: String,
    pub id: Option<String>,
    pub path: String,
    pub severity: LintSeverity,
    pub rule: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classification: Option<BrokenLinkClassification>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_kb: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_kbs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Set on a grouped finding: how many entries it covers. `id` is then null and `path` is
    /// `kb.yaml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    /// The first few entry ids behind a grouped finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<String>,
}

impl LintFinding {
    pub fn new(
        kb: impl Into<String>,
        id: Option<String>,
        path: impl Into<String>,
        severity: LintSeverity,
        rule: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            kb: kb.into(),
            id,
            path: path.into(),
            severity,
            rule: rule.into(),
            message: message.into(),
            classification: None,
            target_kb: None,
            candidate_kbs: Vec::new(),
            hint: None,
            count: None,
            examples: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LintOutcome {
    pub library: String,
    pub checked_entries: usize,
    pub error_count: usize,
    pub warning_count: usize,
    #[serde(default, skip_serializing_if = "is_false")]
    pub truncated: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub summary: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_kb: BTreeMap<String, KbLintSummary>,
    #[serde(default)]
    pub broken_links: BrokenLinkBreakdown,
    pub findings: Vec<LintFinding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable_kbs: Vec<UnreadableKb>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QualifiedLinkDetail {
    pub kb: String,
    pub path: String,
    pub line: usize,
    pub from: String,
    pub to: String,
}

impl LintOutcome {
    /// True when a listed finding covers more than one entry, so `ungrouped` would list more.
    pub fn has_grouped_findings(&self) -> bool {
        self.findings.iter().any(|f| f.count.is_some())
    }

    /// The failure when every KB in scope was unreadable, so that no findings does not read as
    /// clean. It carries the first KB's error code, as `lint --kb <name>` does for that KB, and names them all.
    pub fn nothing_readable_error(&self) -> Option<FesError> {
        let first = self.unreadable_kbs.first()?;
        if !self.per_kb.is_empty() {
            return None;
        }
        let names: Vec<&str> = self.unreadable_kbs.iter().map(|u| u.kb.as_str()).collect();
        Some(
            FesError::new(
                first.error_code,
                format!(
                    "lint checked nothing: no KB in library '{}' could be read (unreadable: {}); '{}' at '{}': {}",
                    self.library,
                    names.join(", "),
                    first.kb,
                    first.path,
                    first.reason
                ),
            )
            .with_suggestion(
                "Check that each KB folder exists and that you may read it; `unreadable_kbs` in the report lists them.",
            ),
        )
    }
}
