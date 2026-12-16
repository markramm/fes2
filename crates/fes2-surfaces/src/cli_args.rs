use clap::{Args, Parser, Subcommand, ValueEnum};
use fes2_model::{EpistemicState, InitTemplate, MetaKind};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OutputFormat {
    /// Human and terminal-agent summary with epistemic badges
    Text,
    /// Pretty-printed JSON object envelope
    Json,
    /// Streaming newline-delimited JSON objects (one record per line for code-mode/jq pipelines)
    Jsonl,
    /// Bare `kb:id` handles (one per line, zero envelope, for piping into `fes get -` or xargs)
    Ids,
    /// YAML document output
    Yaml,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTemplate {
    /// Zero-ceremony progressive formalization: note, claim, synthesis
    Notes,
    /// Truth-functional discovery: note, hypothesis, claim, synthesis, ticket
    Research,
    /// Software engineering: note, adr (auto-numbered), component, backlog_item
    Software,
    /// Minimal schema with plain `note` type only
    Empty,
}

impl From<CliTemplate> for InitTemplate {
    fn from(value: CliTemplate) -> Self {
        match value {
            CliTemplate::Notes => Self::Notes,
            CliTemplate::Research => Self::Research,
            CliTemplate::Software => Self::Software,
            CliTemplate::Empty => Self::Empty,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliEpistemic {
    Verified,
    Supported,
    Unverified,
    Stale,
    Contested,
    Refuted,
    Compromised,
}

impl From<CliEpistemic> for EpistemicState {
    fn from(value: CliEpistemic) -> Self {
        match value {
            CliEpistemic::Verified => Self::Verified,
            CliEpistemic::Supported => Self::Supported,
            CliEpistemic::Unverified => Self::Unverified,
            CliEpistemic::Stale => Self::Stale,
            CliEpistemic::Contested => Self::Contested,
            CliEpistemic::Refuted => Self::Refuted,
            CliEpistemic::Compromised => Self::Compromised,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliMetaKind {
    Verification,
    Sweep,
    Challenge,
    WorkLog,
    Review,
    Comment,
}

impl From<CliMetaKind> for MetaKind {
    fn from(value: CliMetaKind) -> Self {
        match value {
            CliMetaKind::Verification => Self::Verification,
            CliMetaKind::Sweep => Self::Sweep,
            CliMetaKind::Challenge => Self::Challenge,
            CliMetaKind::WorkLog => Self::WorkLog,
            CliMetaKind::Review => Self::Review,
            CliMetaKind::Comment => Self::Comment,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "fes2",
    version,
    about = "FeS2 (fes2 / fes) — Composable, truth-functional knowledge engine over Markdown in Git."
)]
pub struct Cli {
    /// Working directory override
    #[arg(short = 'C', long = "cwd", global = true)]
    pub cwd: Option<PathBuf>,

    /// Output format (text, json, jsonl, ids, yaml)
    #[arg(long = "format", global = true, default_value = "text")]
    pub format: OutputFormat,

    /// Shorthand for `--format json`
    #[arg(short = 'j', long = "json", global = true)]
    pub json: bool,

    /// Shorthand for `--format jsonl` (one JSON record per line for pipelines / code-mode)
    #[arg(long = "jsonl", global = true)]
    pub jsonl: bool,

    /// Shorthand for `--format ids` (bare `kb:id` handles, one per line)
    #[arg(long = "ids", global = true)]
    pub ids: bool,

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    pub fn effective_format(&self) -> OutputFormat {
        if self.ids {
            OutputFormat::Ids
        } else if self.jsonl {
            OutputFormat::Jsonl
        } else if self.json {
            OutputFormat::Json
        } else {
            self.format
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Initialize a knowledge base with a progressive v2 kb.yaml schema
    Init {
        /// Target directory to initialize (defaults to current directory)
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Knowledge base identifier (defaults to slugified directory name)
        #[arg(long)]
        name: Option<String>,
        /// Starter schema template (notes, research, software, empty)
        #[arg(long, value_enum, default_value = "notes")]
        template: CliTemplate,
    },

    /// Show KB schema, types, relations, and epistemic counts; or orient to `<ID>` or `<PROFILE> <ID>`
    Orient {
        /// Optional entry ID (or `kb:id`) for a default item brief, or role profile name when `<ID>` is also given
        profile_or_id: Option<String>,
        /// Focal entry ID (or `kb:id`) when `<PROFILE_OR_ID>` names a declared `orient_profile`
        id: Option<String>,
        /// Filter or disambiguate knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Word budget cap for role-profiled item orientation
        #[arg(long = "budget")]
        budget: Option<usize>,
    },

    /// Search and filter entries with epistemic verdicts, `content_hash`, and facet counts
    #[command(visible_alias = "search")]
    Query(QueryArgs),

    /// Read one or more entries (`<ID>`, `<KB>:<ID>`, or `-` to read newline-delimited IDs from stdin)
    #[command(visible_alias = "show")]
    Get {
        /// Entry ID(s), `<kb>:<id>` handle(s), or `-` to read IDs from stdin
        #[arg(value_name = "ID", required = true)]
        targets: Vec<String>,
        /// Optional knowledge base name when IDs are unqualified
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Truncate Markdown body preview to N lines (marks `body_truncated: true`)
        #[arg(long = "max-lines")]
        max_lines: Option<usize>,
    },

    /// Read a specific heading subtree or `^block-id` span with its verification `value_hash`
    Section {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Positional selector (`^block-id`, `block:^block-id`, `#heading`, or `heading:slug`)
        selector: Option<String>,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Heading title or slug to extract
        #[arg(long)]
        heading: Option<String>,
        /// Trailing `^block-id` anchor to extract
        #[arg(long)]
        block: Option<String>,
    },

    /// List outgoing and incoming graph links (with inverse relations and neighbor epistemic states)
    #[command(visible_alias = "links")]
    Neighbors {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },

    /// Create a new Markdown entry validated against kb.yaml
    Create(CreateArgs),

    /// Surgically patch frontmatter fields, headings, or `^blocks` without reformatting untouched bytes
    Patch(PatchArgs),

    /// Move an entry to a new relative `.md` path inside its KB
    Move {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// New relative `.md` path within the KB root
        new_path: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },

    /// Delete an entry and its companion `.kb/meta/` ledger
    Delete {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
    },

    /// Inspect or append hash-anchored verifications, negative sweeps, challenges, and logs
    #[command(subcommand)]
    Meta(MetaSubcommand),

    /// Validate schema conformance, paths, links, gates, and epistemic staleness
    Lint {
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },

    /// Force an incremental or full synchronization of the SQLite WAL index
    Sync {
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },

    /// Inspect active library scope and derived SQLite cache health
    Health,

    /// Execute newline-delimited JSON argv commands (`["patch", "kb:id", ...]`) from stdin in one session (Code Mode)
    Batch,

    /// Record an agent or human tool usability friction report (ADR-0005)
    Feedback {
        /// Short kebab-case topic slug for `YYYY-MM-DD-<slug>.md`
        #[arg(long)]
        slug: String,
        /// User persona (`agent`, `worker`, `reviewer`, `human`, etc.)
        #[arg(long, default_value = "agent")]
        persona: String,
        /// Task or command being attempted
        #[arg(long, default_value = "cli")]
        context: String,
        /// Friction points, failed flag guesses, or confusing outputs observed
        #[arg(long)]
        friction: String,
        /// Workflows or outputs that worked smoothly on the first try
        #[arg(long = "worked-well")]
        worked_well: Option<String>,
        /// Target feedback directory (defaults to `./feedback`)
        #[arg(long)]
        dir: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Lexical FTS5 search terms (omit for pure structured/epistemic filtering)
    pub text: Option<String>,
    /// Restrict search to specific KB(s)
    #[arg(short = 'k', long = "kb")]
    pub kbs: Vec<String>,
    /// Filter by entry type declared in `kb.yaml`
    #[arg(short = 't', long = "type")]
    pub entry_type: Option<String>,
    /// Filter by tag
    #[arg(long)]
    pub tag: Option<String>,
    /// Filter by frontmatter field (`FIELD=VALUE`, repeatable)
    #[arg(short = 'w', long = "where")]
    pub where_clauses: Vec<String>,
    /// Filter by computed truth-functional epistemic state (`compromised`, `stale`, `contested`, `verified`, etc.)
    #[arg(long = "epistemic", value_enum)]
    pub epistemic: Option<CliEpistemic>,
    /// Aggregate facet counts by field name, `epistemic`, or `kb`
    #[arg(long = "group-by")]
    pub group_by: Option<String>,
    /// Maximum hits to return
    #[arg(long, default_value_t = 25)]
    pub limit: usize,
    /// Pagination offset
    #[arg(long, default_value_t = 0)]
    pub offset: usize,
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
    /// Frontmatter field `KEY=VALUE` (repeatable; single values auto-coerce on `ref_list`/`list`, or pass JSON `KEY=["a","b"]`)
    #[arg(short = 'f', long = "field")]
    pub fields: Vec<String>,
    /// Markdown body prose (supports headings, `[[wikilinks]]`, and trailing `^block-id` anchors)
    #[arg(short = 'b', long = "body", default_value = "")]
    pub body: String,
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
    /// Explanation required by guarded `state_machine` transitions
    #[arg(long)]
    pub reason: Option<String>,
    /// Set frontmatter field `KEY=VALUE` (repeatable)
    #[arg(long = "set")]
    pub sets: Vec<String>,
    /// Append item `KEY=ITEM` to a list or `ref_list` field (idempotent, repeatable)
    #[arg(long = "append")]
    pub appends: Vec<String>,
    /// Remove item `KEY=ITEM` from a list or `ref_list` field (repeatable)
    #[arg(long = "remove")]
    pub removes: Vec<String>,
    /// Remove an optional frontmatter key completely
    #[arg(long = "unset")]
    pub unsets: Vec<String>,
    /// Replace body text under Markdown heading `<HEADING>` (requires `--content`)
    #[arg(long = "replace-section")]
    pub replace_section: Option<String>,
    /// Append body text to Markdown heading `<HEADING>`, creating it if absent (requires `--content`)
    #[arg(long = "append-section")]
    pub append_section: Option<String>,
    /// Replace paragraph carrying trailing `^<BLOCK_ID>` while preserving the `^block-id` anchor (requires `--content`)
    #[arg(long = "replace-block")]
    pub replace_block: Option<String>,
    /// Markdown text payload for `--replace-section`, `--append-section`, or `--replace-block`
    #[arg(long = "content")]
    pub content: Option<String>,
    /// Preview unified diff and simulated post-patch `epistemic_state` without writing bytes
    #[arg(long = "dry-run")]
    pub dry_run: bool,
}

#[derive(Debug, Subcommand)]
pub enum MetaSubcommand {
    /// List companion `.kb/meta/` records and live verification freshness
    List {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Filter by record kind
        #[arg(long, value_enum)]
        kind: Option<CliMetaKind>,
    },
    /// Record a hash-anchored verification on `entry`, `field:<name>`, `block:<^id>`, `heading:<slug>`, or `quote`
    Verify {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Content selector to hash-anchor (`entry`, `field:<name>`, `block:<^id>`, `heading:<slug>`, or `quote`)
        #[arg(long, default_value = "entry")]
        target: String,
        /// Exact quoted phrase from body when `--target quote` is used (whitespace-normalized)
        #[arg(long)]
        quote: Option<String>,
        /// Citation, file path, URL, or primary-source identifier
        #[arg(long = "source")]
        source_ref: Option<String>,
        /// Author handle recording the verification
        #[arg(long, default_value = "agent")]
        author: String,
        /// Verification notes
        #[arg(long)]
        note: String,
    },
    /// Record a search sweep (`negative` logs coverage; `supports_absence` corroborates an absence claim; `contradicts` contests a positive hypothesis)
    Sweep {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Archive, database, log source, or query scope searched
        #[arg(long)]
        scope: String,
        /// Epistemic effect: `negative` (coverage only, default), `supports_absence` (marks `supported`), or `contradicts` (marks `contested`)
        #[arg(long, default_value = "negative")]
        verdict: String,
        /// Author handle recording the sweep
        #[arg(long, default_value = "agent")]
        author: String,
        /// Exact query run and negative/disconfirming observation
        #[arg(long)]
        note: String,
    },
    /// Raise an explicit counter-evidence challenge against an entry or anchor (marks `contested`)
    Challenge {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Optional specific anchor (`entry`, `field:<name>`, `block:<^id>`, `heading:<slug>`, `quote`)
        #[arg(long, default_value = "entry")]
        target: String,
        /// Optional quoted span being challenged
        #[arg(long)]
        quote: Option<String>,
        /// Counter-evidence source reference
        #[arg(long = "source")]
        source_ref: Option<String>,
        /// Author handle raising the challenge
        #[arg(long, default_value = "agent")]
        author: String,
        /// Explanation of the contradiction or flaw
        #[arg(long)]
        note: String,
    },
    /// Append a `work_log`, `review`, or `comment` record
    Log {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        #[arg(long, value_enum, default_value = "work-log")]
        kind: CliMetaKind,
        #[arg(long)]
        verdict: Option<String>,
        /// Author handle appending the log
        #[arg(long, default_value = "agent")]
        author: String,
        #[arg(long)]
        note: String,
    },
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn clap_command_tree_is_valid_and_collision_free() {
        Cli::command().debug_assert();
    }
}
