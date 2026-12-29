//! Arguments of `fes meta`, `fes claims`, `fes kb`, `fes library` and `fes cache`, and the value
//! enums shared across commands: output format, init template, epistemic state, meta record kind.

use clap::{Args, Subcommand, ValueEnum};
use fes2_model::{EpistemicState, InitTemplate, MetaKind};
use std::path::PathBuf;

const VERIFY_HELP: &str = "\
PROVENANCE & SOURCE-TIER RULES:
  - Positive verifications (`--verdict verified`) require an external `--source` (or `--source-hash`).
  - Internal KB handles (`kb:<id>` or `<known-kb>:<id>`) are rejected as self-citations unless `epistemic.allow_kb_self_citation: true`.
  - Tiers `1A` (primary artifact), `1B` (official record), and `2` (corroborated secondary) can promote to `verified` (with external `--source`).
  - Tier `3` (uncorroborated/preliminary) is recorded for auditability but cannot promote an entry to `verified`.

PROVISO HIT INGEST (--from-proviso <PATH|->):
  - Accepts real Proviso `Hit` JSON from single-source searches (`results[0].url` / `results[0].meta.record_id` -> `proviso:record:<id>`) and `extract` (`target`, `raw_sha256`, `archived.extracted.sha256`, `matches[0]`, `provenance.verbatim_text_layer`).
  - Computes `--as-of` automatically from `now - coverage.cache_age_s` unless `--as-of` is explicitly passed.
  - Requires explicit `--source-tier 1A|1B|2` (never auto-promotes `web`/`news`/`gdelt` or arbitrary `extract` URLs to `1A`).
  - Refuses `VerifiedAbsence`, `AccessBlocker`, `RateLimited`, `AwaitingHuman`, `Held`, and OCR grep misses (`grep_matched: false`).
  - PIPEFAIL NOTE: Proviso returns non-zero exit codes `10` (Hit) and `11` (VerifiedAbsence). Under `set -euo pipefail`, capture stdout + exit code before piping:
      rc=0; proviso ... --json >\"$TMP\" || rc=$?; [ \"$rc\" -eq 10 ] && fes meta verify <id> --from-proviso \"$TMP\" --source-tier 1B --note \"...\"";

const SWEEP_PROVISO_HELP: &str = "\
PROVISO JSON SCHEMA (--from-proviso <PATH|->):
  Required fields:
    outcome (or status):
      \"VerifiedAbsence\"  Corroborates absence (verdict=supports_absence).
                         Search: requires `coverage.is_clean == true` (or legacy v0.2.0 fallback: non-empty `coverage.queried` with empty `rate_limited`/`errored`).
                         Extract: retains `target`, `raw_sha256`, `archived`, `provenance.verbatim_text_layer` (refuses OCR `verbatim_text_layer: false`).
                         Investigate: requires `summary.is_complete == true` with clean child outcomes.
      \"Hit\"              Positive hit (verdict=corroborates); refuses OCR misses (`grep_matched: false`).
      \"AccessBlocker\" / \"RateLimited\" / \"AwaitingHuman\" / \"Held\":
                         Rejected as sweeps; log instead with `fes meta log <id> --kind work-log`.
  Metadata & defaults:
    Derives default `scope` from `asked[0].source` / `probes[0].source` / `target` / `investigated_sources` (never raw `query`),
    derives default `note` from `searched` + `not_searched`/`caveats`, and preserves `searched`, `probes`, `coverage.{queried,responsive,cache_age_s}`, `raw_sha256`, and `archived`.
  PIPEFAIL NOTE (exit codes 10=Hit, 11=VerifiedAbsence):
    Under `set -euo pipefail`, capture stdout + exit code first:
      rc=0; proviso ... --json >\"$TMP\" || rc=$?; [ \"$rc\" -eq 11 ] && fes meta sweep <id> --from-proviso \"$TMP\"";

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
    /// Markdown table or document output
    #[value(alias = "md")]
    Markdown,
    /// Compact text/Markdown with terse CAS/ref footer for CLI coding agents
    Agent,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTemplate {
    /// Zero-ceremony progressive formalization: note, claim, synthesis
    Notes,
    /// Truth-functional discovery: note, hypothesis, claim, synthesis, ticket
    Research,
    /// Editorial drafting, revision, and fact-checking: note, source, claim, draft
    Editorial,
    /// Software engineering: note, adr (auto-numbered), component, validation, convention, backlog_item
    Software,
    /// Product planning & visual design: comp, framework_note, adr, design, milestone, backlog_item
    Vibecheck,
    /// Minimal schema with plain `note` type only
    Empty,
}

impl From<CliTemplate> for InitTemplate {
    fn from(value: CliTemplate) -> Self {
        match value {
            CliTemplate::Notes => Self::Notes,
            CliTemplate::Research => Self::Research,
            CliTemplate::Editorial => Self::Editorial,
            CliTemplate::Software => Self::Software,
            CliTemplate::Vibecheck => Self::Vibecheck,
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
    PassLog,
    Review,
    Absorption,
    Comment,
}

impl From<CliMetaKind> for MetaKind {
    fn from(value: CliMetaKind) -> Self {
        match value {
            CliMetaKind::Verification => Self::Verification,
            CliMetaKind::Sweep => Self::Sweep,
            CliMetaKind::Challenge => Self::Challenge,
            CliMetaKind::WorkLog => Self::WorkLog,
            CliMetaKind::PassLog => Self::PassLog,
            CliMetaKind::Review => Self::Review,
            CliMetaKind::Absorption => Self::Absorption,
            CliMetaKind::Comment => Self::Comment,
        }
    }
}

#[derive(Debug, Args)]
pub struct ChangesArgs {
    /// Start after this point: the `next` cursor from an earlier run, a duration (`2h`, `7d`),
    /// or a date (`2026-12-28`). Without it, the whole log that is kept
    #[arg(long = "since", conflicts_with = "git")]
    pub since: Option<String>,
    /// Only changes in this knowledge base
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// The most log records to read
    #[arg(long = "limit", default_value_t = 500)]
    pub limit: usize,
    /// Ask git instead of the log: `<rev>` (to HEAD) or `<rev>..<rev>`. Committed changes only
    #[arg(long = "git", value_name = "REV[..REV]")]
    pub git: Option<String>,
}

#[derive(Debug, Args)]
pub struct ClaimsArgs {
    /// Entry ID or `<kb>:<id>` handle
    pub id: String,
    /// Optional knowledge base name when ID is unqualified
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Filter claims by verification outcome (e.g. `verified`, `supported`, `stale`, `unverified`)
    #[arg(long = "outcome")]
    pub outcome: Option<String>,
    /// Filter claims by read status (e.g. `fetched`, `unread`)
    #[arg(long = "read")]
    pub read: Option<String>,
    /// Filter claims by claim `type` field (e.g. `metric`, `amount`, `date`)
    #[arg(short = 't', long = "type")]
    pub claim_type: Option<String>,
}

#[derive(Debug, Args)]
pub struct MetaVerifyArgs {
    /// Entry ID or `<kb>:<id>` handle
    pub id: String,
    #[arg(short = 'k', long = "kb")]
    pub kb: Option<String>,
    /// Content selector to hash-anchor (`entry`, `field:<name>`, `^block-id`, `block:^id`, `#heading`, `heading:slug`, or `quote`)
    #[arg(long, default_value = "entry")]
    pub target: String,
    /// Exact quoted phrase from body when `--target quote` is used (whitespace-normalized)
    #[arg(long, allow_hyphen_values = true)]
    pub quote: Option<String>,
    /// External citation, file path, URL, or primary-source identifier (no `kb:*` self-citations)
    #[arg(long = "source")]
    pub source_ref: Option<String>,
    /// Epistemic source tier (`1A`, `1B`, `2` promote with external `--source`; `3` cannot promote to `verified`)
    #[arg(long = "source-tier")]
    pub source_tier: Option<String>,
    /// BLAKE3/SHA-256 hash of preserved raw source artifact (`blake3:...` / `sha256:...`)
    #[arg(long = "source-hash")]
    pub source_hash: Option<String>,
    /// Hash of extracted/OCR layer used for verification
    #[arg(long = "layer-hash")]
    pub layer_hash: Option<String>,
    /// Specific page, docket line, byte range, or DOM locator within source
    #[arg(long = "locator")]
    pub locator: Option<String>,
    /// Short verbatim excerpt supporting verification
    #[arg(long = "excerpt", allow_hyphen_values = true)]
    pub excerpt: Option<String>,
    /// Effective source date or timestamp (`YYYY-MM-DD` / RFC3339)
    #[arg(long = "as-of")]
    pub as_of: Option<String>,
    /// Import structured Proviso Hit JSON file (`-` for stdin)
    #[arg(long = "from-proviso")]
    pub from_proviso: Option<std::path::PathBuf>,
    /// Editorial verdict (`verified`, `wrong`, `overstated`, `understated`, `unconfirmed`)
    #[arg(long, default_value = "verified")]
    pub verdict: String,
    /// Prior verification record ID (e.g. `m-...`) to explicitly supersede when quote text or anchor changed
    #[arg(long)]
    pub supersedes: Option<String>,
    /// Actor recording the verification (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
    #[arg(long, alias = "actor")]
    pub author: Option<String>,
    /// Verification notes (optional with --from-proviso)
    #[arg(long, alias = "reason", allow_hyphen_values = true)]
    pub note: Option<String>,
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
        /// Truncate long record notes cleanly to single-line summaries in text output
        #[arg(long, visible_alias = "summary")]
        compact: bool,
        /// Show only the N most recent meta records (must be >= 1)
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Show structured prior-vs-current diffs for stale hash-anchored verifications
    StaleDiff {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Optional specific verification record ID (`m-...`)
        #[arg(long = "record")]
        record_id: Option<String>,
    },
    /// Record a hash-anchored verification on `entry`, `field:<name>`, `^block-id`, `#heading`, or `quote`
    #[command(after_help = VERIFY_HELP)]
    Verify(Box<MetaVerifyArgs>),
    /// Record a search sweep (`negative` logs coverage; `supports_absence` corroborates an absence claim; `contradicts` contests a positive hypothesis)
    #[command(after_long_help = SWEEP_PROVISO_HELP)]
    Sweep {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Archive, database, log source, or query scope searched (required unless --from-proviso provides scope)
        #[arg(long)]
        scope: Option<String>,
        /// Epistemic effect: `negative` (coverage only, default), `supports_absence` (marks `supported`), or `contradicts` (marks `contested`)
        #[arg(long, default_value = "negative")]
        verdict: String,
        /// Import structured Proviso JSON outcome file (`-` for stdin)
        #[arg(long = "from-proviso")]
        from_proviso: Option<std::path::PathBuf>,
        /// Actor recording the sweep (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        author: Option<String>,
        /// Exact query run and negative/disconfirming observation (optional with --from-proviso)
        #[arg(long, alias = "reason", allow_hyphen_values = true)]
        note: Option<String>,
    },
    /// Raise an explicit counter-evidence challenge against an entry or anchor (marks `contested`)
    Challenge {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Optional specific anchor (`entry`, `field:<name>`, `^block-id`, `#heading`, `quote`)
        #[arg(long, default_value = "entry")]
        target: String,
        /// Optional quoted span being challenged
        #[arg(long, allow_hyphen_values = true)]
        quote: Option<String>,
        /// Counter-evidence source reference
        #[arg(long = "source")]
        source_ref: Option<String>,
        /// Actor raising the challenge (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        author: Option<String>,
        /// Explanation of the contradiction or flaw
        #[arg(long, alias = "reason", allow_hyphen_values = true)]
        note: String,
    },
    /// Resolve an open challenge or contradicting sweep (appends resolution record; clears `contested`)
    Resolve {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Meta record ID of the open challenge or contradicting sweep (`m-...`)
        #[arg(long = "challenge")]
        challenge_id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Actor recording the resolution (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        author: Option<String>,
        /// Explanation of how the challenge was addressed or superseded
        #[arg(long, alias = "reason", allow_hyphen_values = true)]
        note: String,
    },
    /// Inverse of declared `meta_fields` extraction: write declared `.kb/meta/` fields/sub-keys back into entry frontmatter
    Inline {
        /// Optional knowledge base name (defaults to all writable KBs in library)
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Optional single entry ID or `<kb>:<id>` handle to inline
        #[arg(long = "id")]
        id: Option<String>,
        /// Preview unified diffs without writing files
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// Append a `work_log`, `pass_log`, `review`, `absorption`, or `comment` record
    Log {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        #[arg(long, value_enum, default_value = "work-log")]
        kind: CliMetaKind,
        #[arg(long)]
        verdict: Option<String>,
        /// Actor appending the log (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        author: Option<String>,
        #[arg(long, alias = "reason", allow_hyphen_values = true)]
        note: String,
    },
    /// Git merge driver for append-only `.kb/meta/*.jsonl` ledgers (writes sorted deduplicated union to `<ours>`, exits 0)
    MergeDriver {
        /// Ancestor version path (`%O` in git merge driver)
        base: PathBuf,
        /// Current/output version path (`%A` in git merge driver; overwritten in place)
        ours: PathBuf,
        /// Other branch version path (`%B` in git merge driver)
        theirs: PathBuf,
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
        /// Overwrite an existing KB path, allow a duplicate path alias, or replace an unparseable/corrupt host `config.toml`
        #[arg(long, visible_alias = "replace")]
        force: bool,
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
    /// List configured `[libraries.*]` groups and `trusted_library_files` from user config
    List,
    /// Add a canonical `.fes2-library.toml` path to `trusted_library_files` in user config
    Trust {
        /// Path to `.fes2-library.toml` or its containing directory (defaults to nearest ancestor from cwd)
        path: Option<PathBuf>,
    },
    /// Remove a `.fes2-library.toml` path from `trusted_library_files` in user config
    Untrust {
        /// Path to `.fes2-library.toml` or its containing directory (defaults to nearest ancestor from cwd)
        path: Option<PathBuf>,
    },
    /// Show the active library resolution, config source, precedence reason, and shadowed configs
    Which,
    /// Compare the active library definition against a competing or shadowed library config
    Diff {
        /// Optional path to a competing `.fes2-library.toml`, `config.toml`, `kb.yaml`, or directory
        #[arg(long = "other")]
        other: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum CacheSubcommand {
    /// Remove orphaned per-KB SQLite cache databases whose source KB roots no longer exist on disk
    Gc {
        /// Preview orphaned cache databases and reclaimable bytes without deleting files
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}
