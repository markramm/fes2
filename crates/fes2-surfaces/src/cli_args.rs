pub use crate::cli_adopt::AdoptArgs;
pub use crate::cli_artifact_args::{ArtifactSubcommand, CliArtifactLayerKind};
pub use crate::cli_completions::{CliCompleteKind, CompleteArgs, CompletionShell};
pub use crate::cli_edit::EditArgs;
pub use crate::cli_meta_args::{
    CacheSubcommand, ClaimsArgs, CliEpistemic, CliMetaKind, CliTemplate, KbSubcommand,
    LibrarySubcommand, MetaSubcommand, OutputFormat,
};
pub use crate::cli_pulse::PulseArgs;
pub use crate::cli_query_args::{
    CliLintSeverity, CliNeighborDirection, CreateArgs, LinkArgs, LintArgs, MigrateArgs, PatchArgs,
    QueryArgs, TagsArgs, TimelineArgs,
};
pub use crate::cli_queue_args::QueueSubcommand;
pub use crate::cli_serve_args::{McpArgs, ServeArgs};
pub use crate::cli_status::StatusArgs;
pub use crate::setup_skill::{SkillSubcommand, SkillTarget};
use clap::{Parser, Subcommand};
use fes2_model::{ErrorCode, FesError};
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(
    name = "fes2",
    version = crate::cli_version::CLI_VERSION_BANNER,
    about = "FeS2 (fes2 / fes) — Composable, truth-functional knowledge engine over Markdown in Git.",
    after_long_help = crate::cli_help_topics::ROOT_AFTER_LONG_HELP
)]
pub struct Cli {
    /// Working directory override
    #[arg(
        short = 'C',
        long = "cwd",
        global = true,
        help_heading = "Global Options"
    )]
    pub cwd: Option<PathBuf>,

    /// Output format (text, agent, json, jsonl, ids, yaml, markdown; defaults to text on TTY, json when piped, or FES2_FORMAT)
    #[arg(long = "format", global = true, help_heading = "Global Options")]
    pub format: Option<OutputFormat>,

    /// Shorthand for `--format json`
    #[arg(
        short = 'j',
        long = "json",
        global = true,
        help_heading = "Global Options"
    )]
    pub json: bool,

    /// Shorthand for `--format jsonl` (one JSON record per line for pipelines / code-mode)
    #[arg(long = "jsonl", global = true, help_heading = "Global Options")]
    pub jsonl: bool,

    /// Shorthand for `--format ids` (bare `kb:id` handles, one per line)
    #[arg(long = "ids", global = true, help_heading = "Global Options")]
    pub ids: bool,

    /// Show verbose details (hashes, line spans, and expanded schema definitions)
    #[arg(
        short = 'v',
        long = "verbose",
        global = true,
        help_heading = "Global Options"
    )]
    pub verbose: bool,

    /// Bypass local daemon socket auto-routing (equivalent to FES2_NO_DAEMON=1)
    #[arg(long = "no-daemon", global = true, help_heading = "Global Options")]
    pub no_daemon: bool,

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    /// Resolves effective output format: explicit flags (refusing conflicts) -> `FES2_FORMAT` -> TTY auto-detection.
    pub fn resolve_format(&self, stdout_is_tty: bool) -> Result<OutputFormat, FesError> {
        let env_raw = std::env::var("FES2_FORMAT").ok();
        self.resolve_format_with_env(stdout_is_tty, env_raw.as_deref())
    }

    /// Returns explicit CLI format flag when passed (refusing conflicting flags).
    pub fn explicit_format_flag(&self) -> Result<Option<OutputFormat>, FesError> {
        let mut chosen: Option<OutputFormat> = None;
        let mut flag_count = 0usize;
        if let Some(f) = self.format {
            chosen = Some(f);
            flag_count += 1;
        }
        for (enabled, fmt) in [
            (self.json, OutputFormat::Json),
            (self.jsonl, OutputFormat::Jsonl),
            (self.ids, OutputFormat::Ids),
        ] {
            if enabled {
                chosen = Some(fmt);
                flag_count += 1;
            }
        }
        if flag_count > 1 {
            return Err(FesError::new(
                ErrorCode::InvalidArgument,
                "conflicting output format flags: specify at most one of --format, --json, --jsonl, or --ids",
            ));
        }
        Ok(chosen)
    }

    pub fn resolve_format_with_env(
        &self,
        stdout_is_tty: bool,
        env_format: Option<&str>,
    ) -> Result<OutputFormat, FesError> {
        if let Some(fmt) = self.explicit_format_flag()? {
            return Ok(fmt);
        }
        if let Some(raw) = env_format.map(str::trim).filter(|s| !s.is_empty()) {
            return parse_format_env(raw);
        }
        Ok(if stdout_is_tty {
            OutputFormat::Text
        } else {
            OutputFormat::Json
        })
    }
}

fn parse_format_env(raw: &str) -> Result<OutputFormat, FesError> {
    match raw.to_ascii_lowercase().as_str() {
        "text" => Ok(OutputFormat::Text),
        "json" => Ok(OutputFormat::Json),
        "jsonl" => Ok(OutputFormat::Jsonl),
        "ids" => Ok(OutputFormat::Ids),
        "yaml" => Ok(OutputFormat::Yaml),
        "markdown" | "md" => Ok(OutputFormat::Markdown),
        "agent" => Ok(OutputFormat::Agent),
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid FES2_FORMAT '{raw}'; expected text, agent, json, jsonl, ids, yaml, or markdown"
            ),
        )),
    }
}

#[derive(Debug, Subcommand)]
pub enum SchemaSubcommand {
    /// Export the machine-readable FeS2 API, CLI op, error envelope, and SSE event contract offline
    Export,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Initialize a knowledge base with a progressive v2 kb.yaml schema
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_INIT)]
    Init {
        /// Target directory to initialize (defaults to current directory)
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Knowledge base identifier (defaults to slugified directory name)
        #[arg(long)]
        name: Option<String>,
        /// Starter schema template (notes, research, editorial, software, vibecheck, empty)
        #[arg(long, value_enum, default_value = "notes")]
        template: CliTemplate,
    },

    /// Inspect an existing Markdown/Obsidian/Pyrite vault and propose a starter `kb.yaml` v2 without modifying notes
    Adopt(AdoptArgs),

    /// Seed a self-contained sample KB and print a 30-second guided walkthrough (zero host config mutation)
    Demo {
        /// Target directory for the sample KB (defaults to a fresh scratch directory)
        #[arg(long)]
        dir: Option<PathBuf>,
    },

    /// Show KB schema, types, relations, and epistemic counts; or orient to `<ID>`, `<PROFILE> <ID>`, or a static `<PROFILE>`
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_ORIENT)]
    Orient {
        /// Optional entry ID (or `kb:id`) for a default item brief, or role profile name (`<ID>` is optional when every profile section is static)
        profile_or_id: Option<String>,
        /// Focal entry ID (or `kb:id`); required when `<PROFILE_OR_ID>` names a profile with `{id}`-dependent sections
        id: Option<String>,
        /// Filter or disambiguate knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Word budget cap for role-profiled item orientation
        #[arg(long = "budget")]
        budget: Option<usize>,
        /// Atomically claim a WAL TTL lease as `<WORKER>` before returning focal entry context
        #[arg(long = "claim", visible_alias = "worker", alias = "actor")]
        claim: Option<String>,
        /// Lease TTL in seconds when `--claim` is passed
        #[arg(long = "ttl")]
        ttl: Option<u64>,
        /// Record the `--claim` durably on disk (`status`/`assignee` + `.kb/meta/`) so it survives cache rebuilds
        #[arg(long)]
        durable: bool,
        /// Blind-review prose mode: strips frontmatter (except `subtitle`), `meta_tail`, linked sections, HTML comments, and default internal headings (`## Work Log`, `## Revision Log`, `## Fact-Check Log`, `## Open Items`; add `## Sources` or custom headings via `--strip-section` or `kb.yaml` `cold_copy_strip_sections`). Defaults to full uncapped prose unless `--budget` is set, and redacts internal identifiers (`entry_ref`, `kb`, `id`, `path`, hashes, `spans`, `left_out`, neutral `epistemic`) in `--json`
        #[arg(long = "cold-copy")]
        cold_copy: bool,
        /// Additional Markdown heading title to strip under `--cold-copy` (repeatable, e.g. `--strip-section Sources`)
        #[arg(long = "strip-section", value_name = "HEADING")]
        strip_sections: Vec<String>,
        /// Allow reading indexed KB summaries, focal metadata, and body from SQLite cache when source KB folders are unreadable
        #[arg(long = "from-index")]
        from_index: bool,
    },

    /// Show scannable workspace overview: active library, KB counts, leases, stale anchors, and lint summary
    Status(StatusArgs),
    /// Multi-KB Tier-1/Tier-2 triage pulse (asks, leases, lint, stale, ready, review)
    Pulse(PulseArgs),

    /// Open an entry's `.md` file in `$VISUAL`/`$EDITOR`, then sync, validate, and report stale anchors
    Edit(EditArgs),

    /// Inspect effective KB schemas: types, fields, enums, state machines, relations, and orient profiles
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_SCHEMA)]
    Schema {
        #[command(subcommand)]
        action: Option<SchemaSubcommand>,
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Filter schema output to a single declared entry type
        #[arg(short = 't', long = "type")]
        entry_type: Option<String>,
    },

    /// Search and filter entries with epistemic verdicts, `content_hash`, and facet counts
    #[command(visible_alias = "search", after_long_help = crate::cli_help_topics::EXAMPLES_QUERY)]
    Query(QueryArgs),

    /// List faceted tag counts across knowledge bases
    Tags(TagsArgs),

    /// Query entries within a date or temporal range
    Timeline(TimelineArgs),

    /// Append a typed relation link between two entries (`<SRC> <REL> <DST>`)
    Link(LinkArgs),

    /// Read one or more entries (`<ID>`, `<KB>:<ID>`, `<REL_PATH>.md`, or `-` to read newline-delimited IDs from stdin)
    #[command(visible_alias = "show")]
    Get {
        /// Entry ID(s), `<kb>:<id>` handle(s), `<rel_path>.md`, or `-` to read IDs from stdin
        #[arg(value_name = "ID", required_unless_present = "path")]
        targets: Vec<String>,
        /// Optional knowledge base name when IDs are unqualified
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Exact KB-relative `.md` path to disambiguate duplicate entry IDs
        #[arg(long = "path", value_name = "REL_PATH")]
        path: Option<String>,
        /// Truncate Markdown body preview to N lines (marks `body_truncated: true`)
        #[arg(long = "max-lines")]
        max_lines: Option<usize>,
        /// Omit frontmatter `fields` from output
        #[arg(long = "no-fields", visible_alias = "body-only")]
        no_fields: bool,
        /// Rebuild declared `meta_fields` from `.kb/meta/` under a separate `meta_fields` key (never mixed into `fields`)
        #[arg(long = "with-meta-fields")]
        with_meta_fields: bool,
        /// Read indexed entry metadata, body, and epistemic status from SQLite cache when the source KB folder is unreadable
        #[arg(long = "from-index")]
        from_index: bool,
        /// Return heading hierarchy, line spans, and `^block-id` anchors without emitting the full body
        #[arg(long = "outline")]
        outline: bool,
        /// Opt-in detail fields or meta records to include (`claims`, `meta`, `all`, or a `detail: true` field name; repeatable or comma-separated)
        #[arg(long = "include", value_delimiter = ',')]
        include: Vec<String>,
        /// Specific frontmatter field names to project onto the entry (comma-separated or repeatable; conflicts with `--no-fields`)
        #[arg(long = "fields", value_delimiter = ',')]
        fields: Vec<String>,
    },

    /// Inspect an entry's claims joined with their active `.kb/meta/` verification state
    Claims(ClaimsArgs),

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
        /// Traversal hop depth (must be >= 1)
        #[arg(long)]
        depth: Option<usize>,
        /// Edge direction filter (`out`, `in`, or `both`)
        #[arg(long, value_enum)]
        direction: Option<CliNeighborDirection>,
        /// Restrict to specific relation name(s) (repeatable)
        #[arg(long = "relation")]
        relations: Vec<String>,
        /// Maximum neighbor edges to return (must be >= 1)
        #[arg(long)]
        limit: Option<usize>,
    },

    /// Create a new Markdown entry validated against kb.yaml
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_CREATE)]
    Create(CreateArgs),

    /// Surgically patch frontmatter fields, headings, or `^blocks` without reformatting untouched bytes
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_PATCH)]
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
        /// Whole-file `blake3:...` CAS guard hash (required unless `--force` is passed)
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Bypass required `--expect-hash` CAS check on the CLI
        #[arg(long)]
        force: bool,
        /// Preview move destination and checks without touching disk
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Delete an entry (preserving its `.kb/meta/` ledger with a tombstone unless `--purge-meta` is passed)
    Delete {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash (required unless `--force` is passed)
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Bypass required `--expect-hash` CAS check on the CLI
        #[arg(long)]
        force: bool,
        /// Preview unified diff without deleting files from disk
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Permanently remove the companion `.kb/meta/` ledger instead of retaining history
        #[arg(long = "purge-meta")]
        purge_meta: bool,
    },

    /// Inspect or append hash-anchored verifications, negative sweeps, challenges, and logs
    #[command(subcommand)]
    Meta(MetaSubcommand),

    /// Attach, ingest, slice, and verify immutable primary-source artifacts and derived layers
    #[command(subcommand)]
    Artifact(ArtifactSubcommand),

    /// Multi-agent queue inspection, ephemeral WAL TTL leases, status transitions, and pulse
    #[command(subcommand, after_long_help = crate::cli_help_topics::EXAMPLES_QUEUE)]
    Queue(QueueSubcommand),

    /// Commit specific entry `.md` and `.kb/meta/` files without touching unrelated staged changes
    Commit {
        /// Entry ID(s) or `<kb>:<id>` handle(s) to commit
        #[arg(value_name = "ID", required = true)]
        targets: Vec<String>,
        /// Optional knowledge base name when IDs are unqualified
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Commit message
        #[arg(short = 'm', long = "message")]
        message: String,
        /// Show paths that would be committed without touching Git
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Validate schema conformance, paths, links, gates, and epistemic staleness
    Lint(LintArgs),

    /// Extract declared `meta_fields:` into `.kb/meta/` ledgers or `--inline` them back into frontmatter (ADR-0055)
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_MIGRATE)]
    Migrate(MigrateArgs),

    /// Run an incremental synchronization of the derived SQLite WAL index (to rebuild from scratch, run `fes cache gc` then `fes sync`)
    Sync {
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Incrementally compute and cache passage embeddings (`AllMiniLML6V2Q`, cached in `$FES2_MODEL_CACHE_DIR` or `~/.cache/fes2/models`) for semantic/hybrid search
        #[arg(long = "embed")]
        embed: bool,
    },

    /// Inspect active library scope and derived SQLite cache health
    Health,

    /// Manage derived SQLite cache databases (`gc`)
    Cache {
        #[command(subcommand)]
        action: CacheSubcommand,
    },

    /// Execute newline-delimited JSON argv commands (`["patch", "kb:id", ...]`) from stdin in one session (Code Mode)
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_BATCH)]
    Batch,

    /// Run a persistent local daemon (loopback HTTP + SSE + Streamable HTTP /mcp + optional Unix socket)
    Serve(ServeArgs),

    /// Run static 15-tool MCP JSON-RPC 2.0 server over stdio (8 read tools with `--read-only`)
    Mcp(McpArgs),

    /// Print or write `.mcp.json` configuration snippet for MCP clients
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_MCP_SETUP)]
    McpSetup {
        /// Write or merge `.mcp.json` in the target project root
        #[arg(long)]
        project: bool,
        /// Binary name or path for the MCP command (defaults to `fes2`)
        #[arg(long, default_value = "fes2")]
        command: String,
        /// Omit `-C <cwd>` args so `fes2 mcp` resolves via user config (`~/.config/fes2/config.toml`) or client cwd
        #[arg(long = "no-cwd")]
        no_cwd: bool,
        /// Replace a differing existing `mcpServers.fes2` entry or unparseable `.mcp.json`
        #[arg(long)]
        force: bool,
    },

    /// Install bundled FeS2 agent skill files for coding agents
    Skill {
        #[command(subcommand)]
        action: SkillSubcommand,
    },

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

    /// Manage operator KB registry (`~/.config/fes2/config.toml`, `$XDG_CONFIG_HOME/fes2/config.toml`, or `$FES2_CONFIG`)
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_KB)]
    Kb {
        #[command(subcommand)]
        action: KbSubcommand,
    },

    /// Manage library trust and `.fes2-library.toml` authorization
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_LIBRARY)]
    Library {
        #[command(subcommand)]
        action: LibrarySubcommand,
    },

    /// Print structured binary, API, MCP, kb.yaml, and SQLite index schema version metadata
    Version,

    /// Read built-in topic reference guides (`schema`, `query-syntax`, `epistemics`, `queues`, `libraries-and-trust`)
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_GUIDE)]
    Guide {
        /// Topic slug (`schema`, `query-syntax`, `epistemics`, `queues`, `libraries-and-trust`, or `topics`)
        topic: Option<String>,
    },

    /// Generate shell completion scripts for `bash`, `zsh`, or `fish`
    #[command(after_long_help = crate::cli_help_topics::EXAMPLES_COMPLETIONS)]
    Completions {
        /// Target shell (`bash`, `zsh`, or `fish`)
        #[arg(value_enum)]
        shell: CompletionShell,
    },

    /// Fast hidden dynamic tab-completion callback backed by the warm SQLite index
    #[command(name = "__complete", hide = true)]
    Complete(CompleteArgs),
}

#[cfg(test)]
mod tests {
    use super::{Cli, OutputFormat};
    use clap::{CommandFactory, Parser};

    #[test]
    fn clap_command_tree_is_valid_and_collision_free() {
        Cli::command().debug_assert();
    }

    #[test]
    fn resolve_format_respects_tty_env_and_refuses_conflicts() {
        let bare = Cli::try_parse_from(["fes", "health"]).unwrap();
        assert_eq!(
            bare.resolve_format_with_env(true, None).unwrap(),
            OutputFormat::Text
        );
        assert_eq!(
            bare.resolve_format_with_env(false, None).unwrap(),
            OutputFormat::Json
        );
        assert_eq!(
            bare.resolve_format_with_env(false, Some("yaml")).unwrap(),
            OutputFormat::Yaml
        );

        let explicit_text = Cli::try_parse_from(["fes", "--format", "text", "health"]).unwrap();
        assert_eq!(
            explicit_text
                .resolve_format_with_env(false, Some("json"))
                .unwrap(),
            OutputFormat::Text
        );
        assert!(Cli::try_parse_from(["fes", "--json", "--jsonl", "health"])
            .unwrap()
            .resolve_format_with_env(true, None)
            .is_err());
        assert!(
            Cli::try_parse_from(["fes", "--format", "text", "--ids", "health"])
                .unwrap()
                .resolve_format_with_env(true, None)
                .is_err()
        );
        assert!(bare.resolve_format_with_env(true, Some("bogus")).is_err());

        let parsed_commit = Cli::try_parse_from(["fes", "commit", "a", "-m", "msg"]).unwrap();
        assert!(matches!(
            parsed_commit.command,
            super::Commands::Commit { .. }
        ));
        let md_fmt = Cli::try_parse_from(["fes", "--format", "markdown", "tags"]).unwrap();
        assert_eq!(
            md_fmt.resolve_format_with_env(true, None).unwrap(),
            OutputFormat::Markdown
        );
        assert!(matches!(md_fmt.command, super::Commands::Tags(_)));

        for cmd in [
            "fes kb list",
            "fes kb add mykb ./kb --library prod",
            "fes kb remove mykb",
            "fes kb discover .",
            "fes kb import-v1 ./config.yaml --library prod --dry-run --skip-missing",
            "fes library trust",
            "fes timeline 2026-01..2026-12",
            "fes link a supports b",
            "fes --no-daemon health",
        ] {
            assert!(
                Cli::try_parse_from(cmd.split_whitespace()).is_ok(),
                "cmd failed: {cmd}"
            );
        }
    }

    #[test]
    fn patch_accepts_f_field_and_set_in_order() {
        let cli = Cli::try_parse_from([
            "fes",
            "patch",
            "my-entry",
            "-f",
            "a=1",
            "--set",
            "b=2",
            "--field",
            "c=3",
            "-f",
            "a=4",
        ])
        .unwrap();
        let super::Commands::Patch(args) = cli.command else {
            panic!("expected Patch command");
        };
        assert_eq!(args.sets, vec!["a=1", "b=2", "c=3", "a=4"]);
    }

    #[test]
    fn create_accepts_set_alias_for_field() {
        let cli = Cli::try_parse_from([
            "fes",
            "create",
            "--title",
            "T",
            "-f",
            "a=1",
            "--set",
            "b=2",
        ])
        .unwrap();
        let super::Commands::Create(args) = cli.command else {
            panic!("expected Create command");
        };
        assert_eq!(args.fields, vec!["a=1", "b=2"]);
    }
}
