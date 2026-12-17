use clap::{Subcommand, ValueEnum};
use fes2_model::{EpistemicState, InitTemplate, MetaKind};

const VERIFY_HELP: &str = "\
PROVENANCE & SOURCE-TIER RULES:
  - Positive verifications (`--verdict verified`) require an external `--source` (or `--source-hash`).
  - Internal KB handles (`kb:<id>` or `<known-kb>:<id>`) are rejected as self-citations unless `epistemic.allow_kb_self_citation: true`.
  - Tiers `1A` (primary artifact), `1B` (official record), and `2` (corroborated secondary) can promote to `verified` (with external `--source`).
  - Tier `3` (uncorroborated/preliminary) is recorded for auditability but cannot promote an entry to `verified`.";

const SWEEP_PROVISO_HELP: &str = "\
PROVISO JSON SCHEMA (--from-proviso <PATH|->):
  Required fields:
    outcome (or status):
      \"VerifiedAbsence\"  Corroborates absence (verdict=supports_absence); REQUIRES coverage.is_clean == true.
      \"Hit\"              Positive hit (verdict=corroborates).
      \"AccessBlocker\" / \"RateLimited\" / \"AwaitingHuman\" / \"Held\":
                         Rejected as sweeps; log instead with `fes meta log <id> --kind work-log`.
    coverage.is_clean:   Boolean; must be `true` for VerifiedAbsence.
  Optional fields:
    scope / source / query, note / summary,
    coverage: { \"is_clean\": true, \"asked\": [...], \"not_searched\": [...], \"caveats\": [...] }
  Example:
    {\"outcome\":\"VerifiedAbsence\",\"scope\":\"pacer-2026\",\"coverage\":{\"is_clean\":true,\"asked\":[\"docket-9\"],\"not_searched\":[]}}";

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
    /// Record a hash-anchored verification on `entry`, `field:<name>`, `^block-id`, `#heading`, or `quote`
    #[command(after_help = VERIFY_HELP)]
    Verify {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Content selector to hash-anchor (`entry`, `field:<name>`, `^block-id`, `block:^id`, `#heading`, `heading:slug`, or `quote`)
        #[arg(long, default_value = "entry")]
        target: String,
        /// Exact quoted phrase from body when `--target quote` is used (whitespace-normalized)
        #[arg(long, allow_hyphen_values = true)]
        quote: Option<String>,
        /// External citation, file path, URL, or primary-source identifier (no `kb:*` self-citations)
        #[arg(long = "source")]
        source_ref: Option<String>,
        /// Epistemic source tier (`1A`, `1B`, `2` promote with external `--source`; `3` cannot promote to `verified`)
        #[arg(long = "source-tier")]
        source_tier: Option<String>,
        /// BLAKE3/SHA-256 hash of preserved raw source artifact (`blake3:...` / `sha256:...`)
        #[arg(long = "source-hash")]
        source_hash: Option<String>,
        /// Hash of extracted/OCR layer used for verification
        #[arg(long = "layer-hash")]
        layer_hash: Option<String>,
        /// Specific page, docket line, byte range, or DOM locator within source
        #[arg(long = "locator")]
        locator: Option<String>,
        /// Short verbatim excerpt supporting verification
        #[arg(long = "excerpt", allow_hyphen_values = true)]
        excerpt: Option<String>,
        /// Effective source date or timestamp (`YYYY-MM-DD` / RFC3339)
        #[arg(long = "as-of")]
        as_of: Option<String>,
        /// Editorial verdict (`verified`, `wrong`, `overstated`, `understated`, `unconfirmed`)
        #[arg(long, default_value = "verified")]
        verdict: String,
        /// Prior verification record ID (e.g. `m-...`) to explicitly supersede when quote text or anchor changed
        #[arg(long)]
        supersedes: Option<String>,
        /// Actor recording the verification (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long)]
        author: Option<String>,
        /// Verification notes
        #[arg(long, allow_hyphen_values = true)]
        note: String,
    },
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
        #[arg(long)]
        author: Option<String>,
        /// Exact query run and negative/disconfirming observation (optional with --from-proviso)
        #[arg(long, allow_hyphen_values = true)]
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
        #[arg(long)]
        author: Option<String>,
        /// Explanation of the contradiction or flaw
        #[arg(long, allow_hyphen_values = true)]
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
        #[arg(long)]
        author: Option<String>,
        /// Explanation of how the challenge was addressed or superseded
        #[arg(long, allow_hyphen_values = true)]
        note: String,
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
        #[arg(long)]
        author: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        note: String,
    },
}
