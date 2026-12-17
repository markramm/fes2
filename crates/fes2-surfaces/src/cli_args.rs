pub use crate::cli_artifact_args::{ArtifactSubcommand, CliArtifactLayerKind};
pub use crate::cli_meta_args::{
    CliEpistemic, CliMetaKind, CliTemplate, MetaSubcommand, OutputFormat,
};
pub use crate::cli_query_args::{
    CliLintSeverity, CliNeighborDirection, CreateArgs, LinkArgs, MigrateArgs, PatchArgs, QueryArgs,
    TagsArgs, TimelineArgs,
};
pub use crate::cli_queue_args::QueueSubcommand;
pub use crate::setup_skill::{SkillSubcommand, SkillTarget};
use clap::{Parser, Subcommand};
use fes2_model::{ErrorCode, FesError};
use std::path::PathBuf;

const BATCH_HELP: &str = "\
EXAMPLE (NDJSON argv in -> NDJSON envelope out):
  printf '[\"health\"]\\n[\"query\",\"rate\",\"--limit\",\"5\"]\\n' | fes batch
  # -> {\"ok\":true,\"step\":0,\"result\":{...}}
  # -> {\"ok\":false,\"step\":1,\"error\":{\"code\":\"INVALID_ARGUMENT\",...}}";

const SERVE_HELP: &str = "\
HTTP / SSE / MCP ENDPOINTS (loopback-only, Bearer token or HttpOnly session cookie):
  POST /auth/session            Exchange Bearer header or JSON body for ephemeral fes2_session cookie
  GET  /api/v2                  Route discovery JSON (routes, sse_kb_filter, mcp_endpoint)
  GET  /api/v2/health           Library and SQLite cache health envelope
  POST /api/v2/rpc              Execute JSON Request envelope against EngineSession
  GET  /api/v2/events?kb=<name> Stream SSE events (optional ?kb=<name> filters to one KB)
  POST /mcp                     Streamable HTTP MCP JSON-RPC 2.0 endpoint";

const EXAMPLES: &str = "\
EXAMPLES:
  fes init ./my-kb --template research
  fes orient                                      # KB schema overview (text on TTY, JSON when piped)
  fes schema                                      # Inspect declared types, fields, relations, states
  fes queue ready                                 # Dispatchable unleased/unblocked work items
  fes orient dev m1-task --claim worker-a         # Atomically acquire WAL lease + load budgeted context
  fes create -t claim --title \"Rate held\" --body-file note.md
  fes query \"rate\" --where status=open --group-by type
  fes patch claim-1 --expect-hash blake3:... --replace-section Summary --content-file - < summary.md
  fes meta verify claim-1 --target ^b1 --source \"filing-p12\" --note \"Confirmed figure\"
  fes meta resolve claim-1 --challenge m-123-0 --note \"Updated source resolves discrepancy\"
  fes commit claim-1 -m \"Verify primary rate figure\"

MULTI-KB LIBRARY (.fes2-library.toml in workspace root):
  library = \"my-workspace\"
  [kbs]
  notes = \"notes\"            # or { path = \"kb/notes\" }";

#[derive(Debug, Parser)]
#[command(
    name = "fes2",
    version,
    about = "FeS2 (fes2 / fes) — Composable, truth-functional knowledge engine over Markdown in Git.",
    after_help = EXAMPLES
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

    /// Output format (text, json, jsonl, ids, yaml, markdown; defaults to text on TTY, json when piped, or FES2_FORMAT)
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

    #[command(subcommand)]
    pub command: Commands,
}

impl Cli {
    /// Resolves effective output format: explicit flags (refusing conflicts) -> `FES2_FORMAT` -> TTY auto-detection.
    pub fn resolve_format(&self, stdout_is_tty: bool) -> Result<OutputFormat, FesError> {
        let env_raw = std::env::var("FES2_FORMAT").ok();
        self.resolve_format_with_env(stdout_is_tty, env_raw.as_deref())
    }

    pub fn resolve_format_with_env(
        &self,
        stdout_is_tty: bool,
        env_format: Option<&str>,
    ) -> Result<OutputFormat, FesError> {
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
        if let Some(fmt) = chosen {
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
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "invalid FES2_FORMAT '{raw}'; expected text, json, jsonl, ids, yaml, or markdown"
            ),
        )),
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
        /// Starter schema template (notes, research, editorial, software, empty)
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
        /// Atomically claim a WAL TTL lease as `<WORKER>` before returning focal entry context
        #[arg(long = "claim")]
        claim: Option<String>,
        /// Lease TTL in seconds when `--claim` is passed
        #[arg(long = "ttl")]
        ttl: Option<u64>,
        /// Record the `--claim` durably on disk (`status`/`assignee` + `.kb/meta/`) so it survives cache rebuilds
        #[arg(long)]
        durable: bool,
        /// Omit all frontmatter fields, meta_tail, and linked sections; emit prose body only
        #[arg(long = "cold-copy")]
        cold_copy: bool,
        /// Allow reading indexed KB summaries, focal metadata, and body from SQLite cache when source KB folders are unreadable
        #[arg(long = "from-index")]
        from_index: bool,
    },

    /// Inspect effective KB schemas: types, fields, enums, state machines, relations, and orient profiles
    Schema {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Filter schema output to a single declared entry type
        #[arg(short = 't', long = "type")]
        entry_type: Option<String>,
    },

    /// Search and filter entries with epistemic verdicts, `content_hash`, and facet counts
    #[command(visible_alias = "search")]
    Query(QueryArgs),

    /// List faceted tag counts across knowledge bases
    Tags(TagsArgs),

    /// Query entries within a date or temporal range
    Timeline(TimelineArgs),

    /// Append a typed relation link between two entries (`<SRC> <REL> <DST>`)
    Link(LinkArgs),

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
        /// Omit frontmatter `fields` from output
        #[arg(long = "no-fields", visible_alias = "body-only")]
        no_fields: bool,
        /// Read indexed entry metadata, body, and epistemic status from SQLite cache when the source KB folder is unreadable
        #[arg(long = "from-index")]
        from_index: bool,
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
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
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
    #[command(subcommand)]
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
    Lint {
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Restrict lint to specific rule IDs (repeatable: `frontmatter_syntax`, `corrupt_meta`, `duplicate_id`, `duplicate_dedupe_key`, `orphan_meta`, `schema_validation`, `enforce_path`, `claimable_ready_gate`, `broken_link`, `missing_asset`, `outside_kb_root`, `relation_topology`, `status_epistemic_mismatch`, `stale_verification`, `compromised_premise`)
        #[arg(long = "rule")]
        rules: Vec<String>,
        /// Minimum finding severity to report (`error` or `warning`)
        #[arg(long = "severity", value_enum)]
        severity: Option<CliLintSeverity>,
        /// Maximum findings to return (must be >= 1)
        #[arg(long)]
        limit: Option<usize>,
        /// Treat soft schema warnings permissively
        #[arg(long)]
        permissive: bool,
        /// Emphasize per-KB rollup summary (including pre-limit broken-link classification totals)
        #[arg(long)]
        summary: bool,
    },

    /// Migrate a v1 knowledge base or legacy `.fes2` archive to v2 `kb.yaml`
    Migrate(MigrateArgs),

    /// Force an incremental or full synchronization of the SQLite WAL index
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

    /// Execute newline-delimited JSON argv commands (`["patch", "kb:id", ...]`) from stdin in one session (Code Mode)
    #[command(after_help = BATCH_HELP)]
    Batch,

    /// Run a persistent local daemon (loopback HTTP + SSE + Streamable HTTP /mcp + optional Unix socket)
    #[command(after_long_help = SERVE_HELP)]
    Serve {
        /// Loopback TCP address (`127.0.0.1:8787` or `127.0.0.1:0`)
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        /// Optional Unix domain socket path for local CLI fast-path RPC (clients connect via `FES2_DAEMON_SOCKET`)
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Bearer token file path (defaults to `$XDG_STATE_HOME/fes2/serve.token` with `0600` permissions)
        #[arg(long = "token-file")]
        token_file: Option<PathBuf>,
    },

    /// Run static 15-tool MCP JSON-RPC 2.0 server over stdio
    Mcp,

    /// Print or write `.mcp.json` configuration snippet for MCP clients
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

    /// Manage operator KB registry (`~/.config/fes2/config.toml` or `$FES2_CONFIG`)
    Kb {
        #[command(subcommand)]
        action: KbSubcommand,
    },

    /// Manage library trust and `.fes2-library.toml` authorization
    Library {
        #[command(subcommand)]
        action: LibrarySubcommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum KbSubcommand {
    /// List configured knowledge bases from user config
    List {
        /// Optional library name filter
        #[arg(long = "library")]
        library: Option<String>,
    },
    /// Register a knowledge base path in user config atomically
    Add {
        /// Knowledge base name
        name: String,
        /// Path to the knowledge base directory containing `kb.yaml`
        path: PathBuf,
        /// Target library name in config (defaults to `default_library`, single library, or `default`)
        #[arg(long = "library")]
        library: Option<String>,
    },
    /// Remove a knowledge base entry from user config atomically
    Remove {
        /// Knowledge base name to remove
        name: String,
        /// Target library name in config (optional when unambiguous)
        #[arg(long = "library")]
        library: Option<String>,
    },
    /// Recursively discover `kb.yaml` directories under `<ROOT>` and register them atomically
    Discover {
        /// Root directory to scan for `kb.yaml` files
        root: PathBuf,
        /// Target library name in config (defaults to `default_library`, single library, or `default`)
        #[arg(long = "library")]
        library: Option<String>,
    },
    /// Import a legacy v1 `config.yaml` (`knowledge_bases: [{ name, path, read_only, description }]`) into user config atomically
    ImportV1 {
        /// Path to legacy v1 `config.yaml`
        path: PathBuf,
        /// Target library name in config (defaults to `default_library`, single library, or `default`)
        #[arg(long = "library")]
        library: Option<String>,
        /// Preview imported entries without writing user config
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Skip entries whose target directory does not exist instead of failing
        #[arg(long = "skip-missing")]
        skip_missing: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum LibrarySubcommand {
    /// Add a canonical `.fes2-library.toml` path to `trusted_library_files` in user config
    Trust {
        /// Path to `.fes2-library.toml` or its containing directory (defaults to nearest ancestor from cwd)
        path: Option<PathBuf>,
    },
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

        let conflict = Cli::try_parse_from(["fes", "--json", "--jsonl", "health"]).unwrap();
        assert!(conflict.resolve_format_with_env(true, None).is_err());

        let conflict_format =
            Cli::try_parse_from(["fes", "--format", "text", "--ids", "health"]).unwrap();
        assert!(conflict_format.resolve_format_with_env(true, None).is_err());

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

        assert!(Cli::try_parse_from(["fes", "kb", "list"]).is_ok());
        assert!(
            Cli::try_parse_from(["fes", "kb", "add", "mykb", "./kb", "--library", "prod"]).is_ok()
        );
        assert!(Cli::try_parse_from(["fes", "kb", "remove", "mykb"]).is_ok());
        assert!(Cli::try_parse_from(["fes", "kb", "discover", "."]).is_ok());
        assert!(Cli::try_parse_from([
            "fes",
            "kb",
            "import-v1",
            "./config.yaml",
            "--library",
            "prod",
            "--dry-run",
            "--skip-missing",
        ])
        .is_ok());
        assert!(Cli::try_parse_from(["fes", "library", "trust"]).is_ok());
        assert!(Cli::try_parse_from(["fes", "timeline", "2026-01..2026-12"]).is_ok());
        assert!(Cli::try_parse_from(["fes", "link", "a", "supports", "b"]).is_ok());
    }
}
