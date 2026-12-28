//! Request types that need no module of their own: the `init` templates, the patch operations,
//! and the `init`, `migrate`, `feedback` and cache garbage-collection requests.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Starter `kb.yaml` templates supporting progressive formalization across team archetypes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InitTemplate {
    /// Zero-ceremony progressive formalization (notes, claims/hypotheses, syntheses).
    Notes,
    /// Truth-functional research & discovery (observations, hypotheses, claims, sources, syntheses, tickets).
    Research,
    /// Editorial drafting, revision, and adversarial fact-checking workflow (drafts, claims, sources, notes).
    Editorial,
    /// Software architecture & pull-kanban (notes, ADRs, components, validations, conventions, backlog).
    Software,
    /// Product-planning & visual design workspace (comps, framework notes, ADRs, designs, milestones, backlog).
    Vibecheck,
    /// Minimal empty v2 `kb.yaml` with `note` only.
    Empty,
}

impl InitTemplate {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Notes => "notes",
            Self::Research => "research",
            Self::Editorial => "editorial",
            Self::Software => "software",
            Self::Vibecheck => "vibecheck",
            Self::Empty => "empty",
        }
    }
}

impl std::fmt::Display for InitTemplate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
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
    ReplaceBody {
        content: String,
    },
}

fn default_cwd() -> std::path::PathBuf {
    std::path::PathBuf::from(".")
}

fn default_init_template() -> InitTemplate {
    InitTemplate::Notes
}

fn default_feedback_persona() -> String {
    "agent".to_owned()
}

fn default_feedback_context() -> String {
    "rpc".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct InitRequest {
    #[serde(default = "default_cwd")]
    pub dir: std::path::PathBuf,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_init_template")]
    pub template: InitTemplate,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct MigrateRequest {
    pub source: std::path::PathBuf,
    #[serde(default)]
    pub out: Option<std::path::PathBuf>,
    #[serde(default)]
    pub in_place: bool,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub max_entries: Option<usize>,
    /// Override target KB name during migration.
    #[serde(default)]
    pub kb_name: Option<String>,
    /// Inverse mode: inline declared `.kb/meta/` fields/sub-keys back into entry frontmatter.
    #[serde(default)]
    pub inline: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct FeedbackRequest {
    #[serde(default = "default_cwd")]
    pub dir: std::path::PathBuf,
    pub slug: String,
    #[serde(default = "default_feedback_persona")]
    pub persona: String,
    #[serde(default = "default_feedback_context")]
    pub command_context: String,
    pub friction: String,
    #[serde(default)]
    pub worked_well: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct CacheGcRequest {
    #[serde(default)]
    pub dry_run: bool,
}
