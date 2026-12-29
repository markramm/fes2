//! The answer to `migrate`.

use super::QualifiedLinkDetail;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RareFieldReport {
    pub kb: String,
    pub entry_type: String,
    pub field: String,
    pub count: usize,
}

/// A file with no `id:` whose pinned ID differs from the ID its path gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PinIdChange {
    pub kb: String,
    pub path: String,
    pub derived_id: String,
    pub pinned_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MigrateOutcome {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    pub dry_run: bool,
    pub in_place: bool,
    /// True when pre-flight `--pin-ids` mode ran.
    #[serde(default)]
    pub pin_ids: bool,
    /// Number of files whose missing `id:` line was newly pinned.
    #[serde(default)]
    pub ids_pinned: usize,
    /// Number of files whose pre-existing `id:` was preserved untouched.
    #[serde(default)]
    pub ids_preserved: usize,
    /// Number of entries whose `type:` frontmatter field was rewritten via `--normalize-types` or `--type-map`.
    #[serde(default)]
    pub types_normalized: usize,
    /// True when `--qualify-cross-kb-links` pass ran.
    #[serde(default)]
    pub qualify_cross_kb_links: bool,
    /// Number of bare `[[slug]]` wikilinks rewritten to `[[target-kb:slug]]`.
    #[serde(default)]
    pub links_qualified: usize,
    /// Number of bare `[[slug]]` wikilinks left untouched due to matching multiple sibling KBs.
    #[serde(default)]
    pub links_ambiguous_skipped: usize,
    /// Number of bare `[[slug]]` wikilinks left untouched because target was absent across the library.
    #[serde(default)]
    pub links_missing_skipped: usize,
    /// Per-link details for bare wikilinks rewritten under `--qualify-cross-kb-links`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualified_links: Vec<QualifiedLinkDetail>,
    /// Per-field totals of declared frontmatter fields/sub-keys moved to `.kb/meta/*.jsonl`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub moved_fields: BTreeMap<String, usize>,
    /// Per-KB, per-field totals of declared frontmatter fields/sub-keys moved to `.kb/meta/*.jsonl`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_kb_moved_fields: BTreeMap<String, BTreeMap<String, usize>>,
    /// Fields declared in synthesized `kb.yaml` from fewer than 3 entries of their type.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rare_fields: Vec<RareFieldReport>,
    #[serde(default)]
    pub kbs_migrated: Vec<String>,
    pub files_scanned: usize,
    pub entries_migrated: usize,
    pub frontmatter_bytes_before: usize,
    pub frontmatter_bytes_after: usize,
    pub meta_records_written: usize,
    pub tier3_downgrades: usize,
    pub yaml_aliases_resolved: usize,
    pub relations_normalized: usize,
    pub out_of_scope_links: usize,
    /// Deterministic unified diffs generated under `--pin-ids --dry-run`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diffs: Vec<String>,
    /// Files whose pinned ID differs from the ID their path gives them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id_changes: Vec<PinIdChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}
