pub use crate::cli_meta_args::{
    CliEpistemic, CliMetaKind, CliTemplate, MetaSubcommand, OutputFormat,
};
pub use crate::cli_queue_args::QueueSubcommand;
pub use crate::setup_skill::SkillTarget;
use clap::{Args, Parser, Subcommand};
use fes2_model::{ErrorCode, FesError};
use std::path::PathBuf;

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
  fes commit claim-1 -m \"Verify primary rate figure\"";

#[derive(Debug, Parser)]
#[command(
    name = "fes2",
    version,
    about = "FeS2 (fes2 / fes) — Composable, truth-functional knowledge engine over Markdown in Git.",
    after_help = EXAMPLES
)]
pub struct Cli {
    /// Working directory override
    #[arg(short = 'C', long = "cwd", global = true)]
    pub cwd: Option<PathBuf>,

    /// Output format (text, json, jsonl, ids, yaml; defaults to text on TTY, json when piped, or FES2_FORMAT)
    #[arg(long = "format", global = true)]
    pub format: Option<OutputFormat>,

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
        _ => Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!("invalid FES2_FORMAT '{raw}'; expected text, json, jsonl, ids, or yaml"),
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
        /// Atomically claim a WAL TTL lease as `<WORKER>` before returning focal entry context
        #[arg(long = "claim")]
        claim: Option<String>,
        /// Lease TTL in seconds when `--claim` is passed
        #[arg(long = "ttl")]
        ttl: Option<u64>,
    },

    /// Inspect effective KB schemas: types, fields, enums, state machines, relations, and orient profiles
    Schema {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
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
        /// Preview unified diff without deleting files from disk
        #[arg(long = "dry-run")]
        dry_run: bool,
    },

    /// Inspect or append hash-anchored verifications, negative sweeps, challenges, and logs
    #[command(subcommand)]
    Meta(MetaSubcommand),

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

    /// Run a persistent local daemon (loopback HTTP + SSE + Streamable HTTP /mcp + optional Unix socket)
    Serve {
        /// Loopback TCP address (`127.0.0.1:8787` or `127.0.0.1:0`)
        #[arg(long, default_value = "127.0.0.1:8787")]
        bind: String,
        /// Optional Unix domain socket path for local CLI fast-path RPC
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
}

#[derive(Debug, Subcommand)]
pub enum SkillSubcommand {
    /// Install the bundled FeS2 skill into a client-specific location
    Install {
        /// Agent harness target (`claude`, `codex`, `cursor`, `antigravity`)
        #[arg(long, value_enum)]
        target: SkillTarget,
        /// Base directory override (defaults to current working directory)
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
    #[arg(short = 'b', long = "body", conflicts_with = "body_file")]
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
    /// Replace body text under Markdown heading `<HEADING>` (requires `--content` or `--content-file`)
    #[arg(long = "replace-section")]
    pub replace_section: Option<String>,
    /// Append body text to Markdown heading `<HEADING>`, creating it if absent (requires `--content` or `--content-file`)
    #[arg(long = "append-section")]
    pub append_section: Option<String>,
    /// Replace paragraph carrying trailing `^<BLOCK_ID>` while preserving the `^block-id` anchor (requires `--content` or `--content-file`)
    #[arg(long = "replace-block")]
    pub replace_block: Option<String>,
    /// Markdown text payload for `--replace-section`, `--append-section`, or `--replace-block`
    #[arg(long = "content", conflicts_with = "content_file")]
    pub content: Option<String>,
    /// Read Markdown text payload from file path (or `-` for stdin)
    #[arg(long = "content-file", conflicts_with = "content")]
    pub content_file: Option<PathBuf>,
    /// Preview unified diff and simulated post-patch `epistemic_state` without writing bytes
    #[arg(long = "dry-run")]
    pub dry_run: bool,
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
    }
}
