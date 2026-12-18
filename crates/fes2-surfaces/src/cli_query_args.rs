use crate::cli_meta_args::CliEpistemic;
use clap::{Args, ValueEnum};
use fes2_model::{PinIdStrategy, SearchMode};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum CliSearchMode {
    #[default]
    Lexical,
    Semantic,
    Hybrid,
}

impl From<CliSearchMode> for SearchMode {
    fn from(mode: CliSearchMode) -> Self {
        match mode {
            CliSearchMode::Lexical => Self::Lexical,
            CliSearchMode::Semantic => Self::Semantic,
            CliSearchMode::Hybrid => Self::Hybrid,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum CliPinIdStrategy {
    #[default]
    Stem,
    Path,
    TitleSlug,
}

impl From<CliPinIdStrategy> for PinIdStrategy {
    fn from(s: CliPinIdStrategy) -> Self {
        match s {
            CliPinIdStrategy::Stem => Self::Stem,
            CliPinIdStrategy::Path => Self::Path,
            CliPinIdStrategy::TitleSlug => Self::TitleSlug,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliLintSeverity {
    Error,
    Warning,
}

impl CliLintSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliNeighborDirection {
    Out,
    In,
    Both,
}

impl CliNeighborDirection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Out => "out",
            Self::In => "in",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Search terms (omit for pure structured/epistemic filtering)
    pub text: Option<String>,
    /// Retrieval mode (`lexical` [default], `semantic` [exact cosine over cached passage embeddings, tau=0.38], or `hybrid` [FTS5 + cosine RRF]; run `fes sync --embed` first)
    #[arg(long = "mode", value_enum, default_value_t = CliSearchMode::Lexical)]
    pub mode: CliSearchMode,
    /// Rescore top candidates (up to 64) with the cross-encoder reranker (replaces hit scores with raw cross-encoder logits)
    #[arg(long = "rerank")]
    pub rerank: bool,
    /// Restrict search to specific KB(s)
    #[arg(short = 'k', long = "kb")]
    pub kbs: Vec<String>,
    /// Exclude specific KB(s) from search (repeatable or comma-separated)
    #[arg(long = "exclude-kb", value_delimiter = ',')]
    pub exclude_kbs: Vec<String>,
    /// Filter by entry type declared in `kb.yaml` (repeatable: `-t claim -t note`)
    #[arg(short = 't', long = "type")]
    pub entry_types: Vec<String>,
    /// Exclude specific entry type(s) and their schema aliases (repeatable or comma-separated)
    #[arg(long = "exclude-type", value_delimiter = ',')]
    pub exclude_types: Vec<String>,
    /// Filter by tag (repeatable: `--tag a --tag b`)
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Exclude entries carrying any of these tag(s) (repeatable or comma-separated)
    #[arg(long = "exclude-tag", value_delimiter = ',')]
    pub exclude_tags: Vec<String>,
    /// Filter by frontmatter field, dotted protocol target, or graph predicate (`quantifiable.value>=1000`, `temporal.overlaps=2025`, `locatable.within=lat,lon,50km`, `graph.descendants_of(parent_org)=kb:id`, `graph.ancestors_of(rel)=kb:id`, `graph.downstream_of(rel)=kb:id`, `graph.upstream_of(rel)=kb:id`, `graph.reachable[(rel)]=kb:id` [excludes wikilinks unless named], `graph.cycles[(rel)]=true`, `graph.max_depth=16`, `graph.via.temporal.overlaps=2025`, `graph.via.verifiable.state=fresh`, `FIELD IN a,b`; repeatable)
    #[arg(short = 'w', long = "where")]
    pub where_clauses: Vec<String>,
    /// Filter by computed truth-functional epistemic state (`compromised`, `stale`, `contested`, `verified`, etc.)
    #[arg(long = "epistemic", value_enum)]
    pub epistemic: Option<CliEpistemic>,
    /// Filter to entries with companion `.kb/meta/` records (bare `--has-meta` matches any kind; `--has-meta=<KIND>` matches a specific kind such as `pass-log` or `verification`)
    #[arg(
        long = "has-meta",
        value_name = "KIND",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "any"
    )]
    pub has_meta: Option<String>,
    /// Filter to entries having at least one `.kb/meta/` record of the given kind (`verification`, `sweep`, `challenge`, `work-log`, `pass-log`, `review`, `absorption`, `comment`; repeatable)
    #[arg(long = "meta-kind", value_name = "KIND")]
    pub meta_kinds: Vec<String>,
    /// Aggregate facet counts by field name, dotted protocol field (`locatable.address`, `quantifiable.unit`), `epistemic`, or `kb`
    #[arg(long = "group-by")]
    pub group_by: Option<String>,
    /// Sort hits (`score`, `date[:asc|:desc]`, `mtime[:asc|:desc]`, `updated[:asc|:desc]`, `importance`, `title`, `id`, or protocol column like `-quantifiable.value`, `temporal.start:asc`, `locatable.distance`)
    #[arg(long = "sort", allow_hyphen_values = true)]
    pub sort: Option<String>,
    /// Include entries at or after ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`; sub-day windows match RFC3339 timestamps/`mtime`, not date-only `YYYY-MM-DD`)
    #[arg(long = "since")]
    pub since: Option<String>,
    /// Include entries at or before ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`)
    #[arg(long = "until")]
    pub until: Option<String>,
    /// Include frontmatter `fields` map on each query hit
    #[arg(long = "include-fields")]
    pub include_fields: bool,
    /// Rebuild declared `meta_fields` from `.kb/meta/` onto each hit under `meta_fields`
    #[arg(long = "with-meta-fields")]
    pub with_meta_fields: bool,
    /// Specific frontmatter field names to project onto hits (comma-separated or repeatable)
    #[arg(long = "fields", value_delimiter = ',')]
    pub fields: Vec<String>,
    /// Return facet counts without listing hit rows (useful with `--group-by`)
    #[arg(long = "facets-only")]
    pub facets_only: bool,
    /// Maximum hits to return (>= 1, or 0 when `--group-by` / `--facets-only` is set)
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// Pagination offset
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
    /// Read newline-delimited queries (plain text or JSON QueryRequest objects) from stdin in a single session
    #[arg(long = "batch")]
    pub batch: bool,
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Target knowledge base name (required only when library has multiple KBs)
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Entry type declared in `kb.yaml` (e.g. `note`, `claim`, `hypothesis`, `synthesis`, `adr`)
    #[arg(short = 't', long = "type", default_value = "note")]
    pub entry_type: String,
    /// Explicit entry ID (defaults to slugified title or `id_template`)
    #[arg(long)]
    pub id: Option<String>,
    /// Human-readable entry title
    #[arg(long)]
    pub title: String,
    /// Optional one-line summary
    #[arg(long)]
    pub summary: Option<String>,
    /// Tag to attach (repeatable: `--tag a --tag b`)
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Frontmatter field `KEY=VALUE` (pass JSON `-f k=["a","b"]` / `-f 'obj={"k":"v"}'` for lists/objects; duplicate keys are rejected)
    #[arg(short = 'f', long = "field")]
    pub fields: Vec<String>,
    /// Markdown body prose (supports headings, `[[wikilinks]]`, and trailing `^block-id` anchors)
    #[arg(
        short = 'b',
        long = "body",
        conflicts_with = "body_file",
        allow_hyphen_values = true
    )]
    pub body: Option<String>,
    /// Read Markdown body from file path (or `-` for stdin)
    #[arg(long = "body-file", conflicts_with = "body")]
    pub body_file: Option<PathBuf>,
    /// Preview unified diff without writing to disk
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct PatchArgs {
    /// Entry ID or `<kb>:<id>` handle
    pub id: String,
    /// Optional knowledge base name
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Whole-file `blake3:...` CAS guard (refuses write with `CONFLICT` if file changed)
    #[arg(long = "expect-hash")]
    pub expect_hash: Option<String>,
    /// Body-only `blake3:...` CAS guard (refuses write with `CONFLICT` if body changed; allows concurrent frontmatter edits)
    #[arg(long = "expect-body-hash")]
    pub expect_body_hash: Option<String>,
    /// Frontmatter-only `blake3:...` CAS guard (refuses write with `CONFLICT` if frontmatter changed; allows concurrent body edits)
    #[arg(long = "expect-frontmatter-hash")]
    pub expect_frontmatter_hash: Option<String>,
    /// Explanation required by guarded `state_machine` transitions
    #[arg(long)]
    pub reason: Option<String>,
    /// Set frontmatter field `KEY=VALUE` (repeatable; pass JSON `--set k=["a"]` or `--set 'obj={"k":"v"}'` for arrays/objects)
    #[arg(long = "set")]
    pub sets: Vec<String>,
    /// Append item `KEY=ITEM` to a list or `ref_list` field (idempotent, repeatable; accepts JSON object `'obj_list={"k":"v"}'`)
    #[arg(long = "append")]
    pub appends: Vec<String>,
    /// Remove item `KEY=ITEM` from a list or `ref_list` field (repeatable; accepts JSON object `'obj_list={"k":"v"}'`)
    #[arg(long = "remove")]
    pub removes: Vec<String>,
    /// Remove an optional frontmatter key completely
    #[arg(long = "unset")]
    pub unsets: Vec<String>,
    /// Replace body text under Markdown heading `<HEADING>` (requires `--content` or `--content-file`)
    #[arg(long = "replace-section")]
    pub replace_section: Option<String>,
    /// Append body text to Markdown heading `<HEADING>`, creating it if absent (requires `--content` or `--content-file`)
    #[arg(long = "append-section")]
    pub append_section: Option<String>,
    /// Replace paragraph carrying trailing `^<BLOCK_ID>` while preserving the `^block-id` anchor (requires `--content` or `--content-file`)
    #[arg(long = "replace-block")]
    pub replace_block: Option<String>,
    /// Replace entire Markdown body from file path (or `-` for stdin) while preserving YAML frontmatter bytes verbatim
    #[arg(long = "replace-body", value_name = "FILE")]
    pub replace_body: Option<PathBuf>,
    /// Markdown text payload for `--replace-section`, `--append-section`, or `--replace-block`
    #[arg(
        long = "content",
        conflicts_with = "content_file",
        allow_hyphen_values = true
    )]
    pub content: Option<String>,
    /// Read Markdown text payload from file path (or `-` for stdin)
    #[arg(long = "content-file", conflicts_with = "content")]
    pub content_file: Option<PathBuf>,
    /// Preview unified diff and simulated post-patch `epistemic_state` without writing bytes
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Bypass required `--expect-hash` (or `--expect-body-hash`) CAS guard for destructive `--replace-body` / `--replace-section` patches on the CLI
    #[arg(long)]
    pub force: bool,
}

#[derive(Debug, Args)]
pub struct MigrateArgs {
    /// Source v1 KB directory, v2 KB/library root (e.g. `.`), or `.fes2` legacy archive to migrate
    pub source: PathBuf,
    /// Output directory for migrated v2 KB (omit when using `--in-place`)
    #[arg(long = "out")]
    pub out: Option<PathBuf>,
    /// Migrate files in place inside `<SOURCE>`
    #[arg(long = "in-place")]
    pub in_place: bool,
    /// Overwrite non-empty `--out` directory or bypass clean-git guard
    #[arg(long)]
    pub force: bool,
    /// Preview migration counts and warnings without writing files
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Maximum number of entries to migrate (useful for bounded pilot runs)
    #[arg(long = "max-entries")]
    pub max_entries: Option<usize>,
    /// Override target KB name in generated `kb.yaml`
    #[arg(long)]
    pub name: Option<String>,
    /// Pin missing `id:` frontmatter fields cleanly without modifying existing IDs or bodies
    #[arg(long = "pin-ids")]
    pub pin_ids: bool,
    /// ID derivation strategy for `--pin-ids` (`stem`, `path`, or `title-slug`)
    #[arg(long = "id-strategy", value_enum, default_value_t = CliPinIdStrategy::Stem)]
    pub id_strategy: CliPinIdStrategy,
    /// Normalize legacy `type:` spelling drift (underscores, spaces, casing) into canonical kebab-case schema names
    #[arg(long = "normalize-types")]
    pub normalize_types: bool,
    /// Path to a YAML or JSON mapping file of explicit legacy-to-canonical type overrides
    #[arg(long = "type-map")]
    pub type_map: Option<PathBuf>,
    /// Rewrite unambiguous bare `[[slug]]` cross-KB wikilinks to `[[target-kb:slug]]`
    #[arg(long = "qualify-cross-kb-links")]
    pub qualify_cross_kb_links: bool,
    /// Inverse mode: inline declared `.kb/meta/` fields/sub-keys back into entry frontmatter
    #[arg(long = "inline")]
    pub inline: bool,
}

#[derive(Debug, Args)]
pub struct TagsArgs {
    /// Restrict tag counts to specific KB(s)
    #[arg(short = 'k', long = "kb")]
    pub kbs: Vec<String>,
    /// Filter by entry type declared in `kb.yaml` (repeatable)
    #[arg(short = 't', long = "type")]
    pub entry_types: Vec<String>,
    /// Filter by frontmatter field or protocol predicate (repeatable)
    #[arg(short = 'w', long = "where")]
    pub where_clauses: Vec<String>,
    /// Include entries at or after ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`; sub-day windows match RFC3339 timestamps/`mtime`, not date-only `YYYY-MM-DD`)
    #[arg(long = "since")]
    pub since: Option<String>,
    /// Include entries at or before ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`)
    #[arg(long = "until")]
    pub until: Option<String>,
}

#[derive(Debug, Args)]
pub struct TimelineArgs {
    /// Optional date/temporal range (`YYYY`, `YYYY-MM`, `START..END`, or relative duration like `7d`, `15m`)
    pub range: Option<String>,
    /// Restrict search to specific KB(s)
    #[arg(short = 'k', long = "kb")]
    pub kbs: Vec<String>,
    /// Filter by entry type declared in `kb.yaml` (repeatable)
    #[arg(short = 't', long = "type")]
    pub entry_types: Vec<String>,
    /// Filter by tag (repeatable)
    #[arg(long = "tag")]
    pub tags: Vec<String>,
    /// Filter by frontmatter field or protocol predicate (repeatable)
    #[arg(short = 'w', long = "where")]
    pub where_clauses: Vec<String>,
    /// Filter by computed truth-functional epistemic state (`compromised`, `stale`, `contested`, `verified`, etc.)
    #[arg(long = "epistemic", value_enum)]
    pub epistemic: Option<CliEpistemic>,
    /// Include entries at or after ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`; sub-day windows match RFC3339 timestamps/`mtime`, not date-only `YYYY-MM-DD`)
    #[arg(long = "since")]
    pub since: Option<String>,
    /// Include entries at or before ISO date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`)
    #[arg(long = "until")]
    pub until: Option<String>,
    /// Sort hits (defaults to `date:asc`; supports `date:desc`, `-date`, `mtime`, `-mtime`, etc.)
    #[arg(long = "sort", allow_hyphen_values = true)]
    pub sort: Option<String>,
    /// Include all frontmatter `fields` on each hit
    #[arg(long = "include-fields")]
    pub include_fields: bool,
    /// Specific frontmatter field names to project onto hits (comma-separated or repeatable)
    #[arg(long = "fields", value_delimiter = ',')]
    pub fields: Vec<String>,
    /// Maximum hits to return (must be >= 1)
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// Pagination offset
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
}

#[derive(Debug, Args)]
pub struct LinkArgs {
    /// Source entry ID or `<kb>:<id>` handle
    pub src: String,
    /// Relation / `ref_list` field name (e.g. `supports`, `tracks`, `touches`, `depends_on`)
    pub rel: String,
    /// Target entry ID or `<kb>:<id>` handle
    pub dst: String,
    /// Optional knowledge base name when `<SRC>` is unqualified
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Whole-file `blake3:...` CAS guard (refuses write with `CONFLICT` if file changed)
    #[arg(long = "expect-hash")]
    pub expect_hash: Option<String>,
    /// Body-only `blake3:...` CAS guard (refuses write with `CONFLICT` if body changed; allows concurrent frontmatter edits)
    #[arg(long = "expect-body-hash")]
    pub expect_body_hash: Option<String>,
    /// Frontmatter-only `blake3:...` CAS guard (refuses write with `CONFLICT` if frontmatter changed; allows concurrent body edits)
    #[arg(long = "expect-frontmatter-hash")]
    pub expect_frontmatter_hash: Option<String>,
    /// Preview unified diff without writing bytes
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Allow intentional forward links to missing targets or bypass `target_types` validation
    #[arg(long)]
    pub force: bool,
}
