//! Arguments of `fes queue`: viewing the work board, claiming items under a lease, and moving
//! them through review.

use crate::cli::queue_actions::queue_subcommand_to_request;
use clap::Subcommand;
use fes2_model::{FesError, Request};

#[derive(Debug, Subcommand)]
pub enum QueueSubcommand {
    /// Show claimable work lanes (projecting active WAL leases as `in_progress`) and active leases
    Board {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Maximum items to display per lane (0 = unlimited)
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Show only the specified lane (case-insensitive)
        #[arg(long)]
        lane: Option<String>,
        /// Emit lane counts only without individual entry rows
        #[arg(long)]
        summary: bool,
        /// Include settled lanes/items (`done`, `cancelled`, `wont_do`, `retired`)
        #[arg(long = "include-settled")]
        include_settled: bool,
    },
    /// List dispatchable (`accepted` / `open`), unleased, unblocked items sorted by priority & rank
    Ready {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Filter by entry type declared in `kb.yaml` (repeatable: `-t task -t draft`)
        #[arg(short = 't', long = "type")]
        entry_types: Vec<String>,
        /// Filter by tag (repeatable: `--tag a --tag b`)
        #[arg(long = "tag")]
        tags: Vec<String>,
        /// Filter by frontmatter field predicate (`priority=high`, `rank<=5`, `kind IN bug,feature`; repeatable)
        #[arg(short = 'w', long = "where")]
        where_clauses: Vec<String>,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
        /// Include open items whose `retest_after` date is strictly in the future
        #[arg(long = "include-future-retest")]
        include_future_retest: bool,
        /// Exclude entries whose ID starts with this prefix (case-insensitive, repeatable: `--exclude-prefix epic-`)
        #[arg(long = "exclude-prefix")]
        exclude_prefixes: Vec<String>,
        /// Exclude container items (referenced via `subtask_of`/`parent`, `epic-*` IDs, or `kind=epic`/`milestone`)
        #[arg(long = "leaf-only")]
        leaf_only: bool,
    },
    /// Diagnose exact readiness status, active lease, unresolved blockers, and missing gates for an entry
    CheckReady {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },
    /// List items currently in `review_state` with active lease and blocker context
    ReviewQueue {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// List age-ordered ready items (by `created`/`date` field or file mtime) to prevent starvation
    Oldest {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// List parked items whose `retest_after` is on or before today (or `--undated` unscheduled parks)
    RetestDue {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Only include items with `parked_awaiting` set and no `retest_after` date
        #[arg(long)]
        undated: bool,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Query active non-settled items carrying structured `ask`, `parked_awaiting`, or flat ask/assignee fields
    Asks {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Filter by `ask.for` (or `parked_awaiting` / `assignee`) actor name
        #[arg(long = "for")]
        for_actor: Option<String>,
        /// Filter by `ask.kind`
        #[arg(long)]
        kind: Option<String>,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Atomically select and lease the top-ranked ready item (exits 0 with empty result if none ready)
    PullNext {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier claiming the item (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Optional run or session identifier
        #[arg(long = "run-id")]
        run_id: Option<String>,
        /// Lease time-to-live in seconds (defaults to kb.yaml `default_ttl_secs` or 1800)
        #[arg(long = "ttl")]
        ttl_secs: Option<u64>,
        /// Record the claim durably on disk (`status`/`assignee` + `.kb/meta/`) so it survives cache rebuilds
        #[arg(long)]
        durable: bool,
        /// Exclude entries whose ID starts with this prefix (case-insensitive, repeatable: `--exclude-prefix epic-`)
        #[arg(long = "exclude-prefix")]
        exclude_prefixes: Vec<String>,
        /// Exclude container items (referenced via `subtask_of`/`parent`, `epic-*` IDs, or `kind=epic`/`milestone`)
        #[arg(long = "leaf-only")]
        leaf_only: bool,
        /// Immediately return role-profiled `orient` context for the claimed item (e.g. `--orient dev`)
        #[arg(long = "orient")]
        orient_profile: Option<String>,
        /// Optional word budget cap when `--orient` is passed
        #[arg(long = "budget")]
        budget_words: Option<usize>,
    },
    /// Acquire or renew an ephemeral WAL TTL lease without dirtying `.md` files (use `--durable` or `write_through: true` for on-disk persistence)
    Claim {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier claiming the item (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Optional run or session identifier
        #[arg(long = "run-id")]
        run_id: Option<String>,
        /// Lease time-to-live in seconds (defaults to kb.yaml `default_ttl_secs` or 1800)
        #[arg(long = "ttl")]
        ttl_secs: Option<u64>,
        /// Record the claim durably on disk (`status`/`assignee` + `.kb/meta/`) so it survives cache rebuilds
        #[arg(long)]
        durable: bool,
    },
    /// Refresh an active WAL lease TTL
    Heartbeat {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier holding the lease (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Extended TTL in seconds (defaults to kb.yaml `default_ttl_secs` or 1800)
        #[arg(long = "ttl")]
        ttl_secs: Option<u64>,
    },
    /// Release an active WAL lease (and durable on-disk claim if present)
    Release {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier releasing the lease (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Override lease ownership check and forcibly release another worker's lease
        #[arg(long)]
        force: bool,
    },
    /// Transition an item to `review` on disk, append a work_log, and release any active WAL lease
    Submit {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier submitting the item (checked against active lease)
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Work summary note recorded in the transition work_log
        #[arg(long, conflicts_with = "reason")]
        note: Option<String>,
        /// Explanation required by guarded state transitions (alias for `--note`)
        #[arg(long, conflicts_with = "note")]
        reason: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Override active lease ownership check
        #[arg(long)]
        force: bool,
    },
    /// Record an independent review verdict (`--approve` or `--request-changes`) and transition status
    Review {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Approve the item and transition to `approved_state` (e.g. `done`)
        #[arg(long, conflicts_with = "request_changes")]
        approve: bool,
        /// Request changes and transition back to `dispatchable_states[0]` / `effective_in_progress_state`
        #[arg(long = "request-changes", conflicts_with = "approve")]
        request_changes: bool,
        /// Reviewer identifier (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        reviewer: Option<String>,
        /// Review rationale (enforces `reason_required` transitions)
        #[arg(long, alias = "note")]
        reason: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Override reviewer independence check (allow self-approval)
        #[arg(long)]
        force: bool,
    },
    /// Park an item with `parked_awaiting` and optional `retest_after` date
    Park {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier parking the item (checked against active lease)
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Who or what the item is awaiting
        #[arg(long)]
        awaiting: String,
        /// Optional `YYYY-MM-DD` date after which the item should be retested
        #[arg(long = "retest-after")]
        retest_after: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Override active lease ownership check
        #[arg(long)]
        force: bool,
    },
    /// Clear `parked_awaiting` and `retest_after` fields to return a parked item to the queue
    Unpark {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier unparking the item (checked against active lease)
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Preview unified diff without modifying files on disk
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Override active lease ownership check
        #[arg(long)]
        force: bool,
        /// Answer text for the parked `[ASK]`, recorded atomically in `.kb/meta/` under the same lock
        #[arg(long)]
        answer: Option<String>,
        /// Author recorded on the `--answer` meta record (defaults to `--worker` / actor)
        #[arg(long)]
        author: Option<String>,
    },
    /// Record an absorption outcome in `.kb/meta/` without touching the entry `.md` file
    Absorb {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier recording the absorption (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Absorption note recorded in `.kb/meta/`
        #[arg(long, alias = "reason")]
        note: String,
    },
    /// Transition a claimable item's disk status using its `kb.yaml` `state_machine`
    Transition {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Target status declared in `kb.yaml` (or pass `--to <STATE>`)
        to_status: Option<String>,
        /// Target status declared in `kb.yaml` (alternative to positional `<TO_STATUS>`)
        #[arg(long = "to", value_name = "STATE")]
        to: Option<String>,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier performing the transition (checked against active lease)
        #[arg(long, alias = "actor")]
        worker: Option<String>,
        /// Explanation required by guarded state transitions
        #[arg(long, alias = "note")]
        reason: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Keep active WAL lease instead of releasing it
        #[arg(long = "keep-lease")]
        keep_lease: bool,
        /// Override active lease ownership check
        #[arg(long)]
        force: bool,
    },
    /// Aggregate active leases, proposed items, and recent `.kb/meta/` activity for coordinator catch-up
    Pulse {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Only include `.kb/meta/` records at or after this date (`YYYY-MM-DD`), RFC3339 timestamp, or relative duration (`15m`, `1h`, `7d`)
        #[arg(long)]
        since: Option<String>,
        /// Maximum recent `.kb/meta/` events to return
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
}

impl QueueSubcommand {
    pub(crate) fn into_request(self) -> Result<Request, FesError> {
        queue_subcommand_to_request(self)
    }
}
