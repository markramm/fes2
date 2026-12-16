use crate::cli_convert::resolve_actor;
use clap::Subcommand;
use fes2_model::{
    ErrorCode, FesError, QueueBoardRequest, QueueClaimRequest, QueueHeartbeatRequest,
    QueuePulseRequest, QueueReadyRequest, QueueReleaseRequest, QueueTransitionRequest, Request,
};

#[derive(Debug, Subcommand)]
pub enum QueueSubcommand {
    /// Show claimable work lanes (projecting active WAL leases as `in_progress`) and active leases
    Board {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },
    /// List dispatchable (`accepted` / `open`), unleased, unblocked items sorted by priority & rank
    Ready {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Maximum number of items to return (0 = unlimited)
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Acquire or renew an ephemeral WAL TTL lease without dirtying `.md` files
    Claim {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier claiming the item (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long)]
        worker: Option<String>,
        /// Optional run or session identifier
        #[arg(long = "run-id")]
        run_id: Option<String>,
        /// Lease time-to-live in seconds
        #[arg(long = "ttl", default_value_t = 1800)]
        ttl_secs: u64,
    },
    /// Refresh an active WAL lease TTL
    Heartbeat {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Worker identifier holding the lease (defaults to FES2_ACTOR / FES2_AUTHOR / USER / "agent")
        #[arg(long)]
        worker: Option<String>,
        /// Extended TTL in seconds
        #[arg(long = "ttl", default_value_t = 1800)]
        ttl_secs: u64,
    },
    /// Release an active WAL lease
    Release {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Require matching worker ownership before releasing
        #[arg(long)]
        worker: Option<String>,
    },
    /// Transition an item to `review` on disk and release any active WAL lease
    Submit {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Explanation required by guarded state transitions
        #[arg(long)]
        reason: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
    },
    /// Transition a claimable item's disk status using its `kb.yaml` `state_machine`
    Transition {
        /// Entry ID or `<kb>:<id>` handle
        id: String,
        /// Target status declared in `kb.yaml`
        to_status: String,
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Explanation required by guarded state transitions
        #[arg(long)]
        reason: Option<String>,
        /// Whole-file `blake3:...` CAS guard hash
        #[arg(long = "expect-hash")]
        expect_hash: Option<String>,
        /// Keep active WAL lease instead of releasing it
        #[arg(long = "keep-lease")]
        keep_lease: bool,
    },
    /// Aggregate active leases, proposed items, and recent `.kb/meta/` activity for coordinator catch-up
    Pulse {
        /// Optional knowledge base name filter
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Only include `.kb/meta/` records at or after this RFC3339 timestamp
        #[arg(long)]
        since: Option<String>,
        /// Maximum recent `.kb/meta/` events to return
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
}

impl QueueSubcommand {
    pub(crate) fn into_request(self) -> Result<Request, FesError> {
        match self {
            Self::Board { kb } => Ok(Request::QueueBoard(QueueBoardRequest { kb })),
            Self::Ready { kb, limit } => Ok(Request::QueueReady(QueueReadyRequest { kb, limit })),
            Self::Claim {
                id,
                kb,
                worker,
                run_id,
                ttl_secs,
            } => Ok(Request::QueueClaim(QueueClaimRequest {
                kb,
                id,
                worker_id: resolve_actor(worker),
                run_id,
                ttl_secs,
            })),
            Self::Heartbeat {
                id,
                kb,
                worker,
                ttl_secs,
            } => Ok(Request::QueueHeartbeat(QueueHeartbeatRequest {
                kb,
                id,
                worker_id: resolve_actor(worker),
                ttl_secs,
            })),
            Self::Release { id, kb, worker } => Ok(Request::QueueRelease(QueueReleaseRequest {
                kb,
                id,
                worker_id: worker,
            })),
            Self::Submit {
                id,
                kb,
                reason,
                expect_hash,
            } => Ok(Request::QueueTransition(QueueTransitionRequest {
                kb,
                id,
                to_status: "review".to_owned(),
                reason,
                expect_hash,
                release_lease: true,
            })),
            Self::Transition {
                id,
                to_status,
                kb,
                reason,
                expect_hash,
                keep_lease,
            } => Ok(Request::QueueTransition(QueueTransitionRequest {
                kb,
                id,
                to_status,
                reason,
                expect_hash,
                release_lease: !keep_lease,
            })),
            Self::Pulse { kb, since, limit } => {
                let parsed: QueuePulseRequest = serde_json::from_value(serde_json::json!({
                    "kb": kb,
                    "since": since,
                    "limit": limit,
                }))
                .map_err(|e| {
                    FesError::new(
                        ErrorCode::InvalidArgument,
                        format!("invalid --since RFC3339 timestamp: {e}"),
                    )
                })?;
                Ok(Request::QueuePulse(parsed))
            }
        }
    }
}
