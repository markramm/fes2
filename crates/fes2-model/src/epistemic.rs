//! An entry's epistemic state (`verified`, `stale`, `contested` and so on), the counts and links
//! that explain it, and the smaller types reported beside it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Computed truth-functional epistemic health of an entry across anchors and graph premises.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CompromisedDep {
    pub kb: String,
    pub id: String,
    pub state: EpistemicState,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MatchVerdict {
    Strong,
    Weak,
    None,
    Filtered,
}

impl MatchVerdict {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strong => "strong",
            Self::Weak => "weak",
            Self::None => "none",
            Self::Filtered => "filtered",
        }
    }
}

impl std::fmt::Display for MatchVerdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpanInfo {
    pub kind: String,
    pub selector: String,
    pub start_line: usize,
    pub end_line: usize,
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
