---
id: m3-queue-claim-validation-lease-ownership-and-cache-split-brain
title: "M3.x: Enforce claimable/state gates on claim, owner-checked lease release, fail-closed cache DB, and durable claim option"
type: backlog_item
summary: "Validate claimable protocol binding, dispatchable_states, and ready gates before issuing leases, require matching worker ownership on lease release, fail closed instead of falling back to /tmp/fes2-cache (plus canonical KB-root lease keying), and support optional durable claims."
kind: bug
status: accepted
milestone: M3
priority: high
effort: M
rank: 20
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0009
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - queue
  - leases
  - concurrency
  - p0
---

# M3.x: Enforce `claimable`/state gates on `claim`, owner-checked release, fail-closed cache DB, and durable claim option

## Goal

Prevent double-claimed tasks, invalid claims on settled or non-claimable entries, accidental stealing/dropping of another worker's lease, and silent `/tmp` cache split-brain across workspace-sandboxed and unsandboxed agents.

## Scope

- **Claim gate enforcement (`fes2-model`, `fes2-engine`):**
  - Add/return `ErrorCode::ProtocolNotBound` when `queue` / `orient --claim` targets an entry whose type does not bind `claimable`.
  - Enforce `dispatchable_states` and unresolved `blocked_by`/`parked_awaiting` gates in both `fes queue claim` and `fes orient --claim` (`ops_queue.rs`, `ops_orient.rs`) so `done` or `blocked` tasks cannot be leased.
- **Owner-checked lease release & idempotent same-holder re-claim (`ops_queue.rs`, `ops_queue_workflows.rs`):**
  - Stop passing `None` to `release_lease` in `queue release`, `queue transition`, and `queue park`; verify `worker_id` matches the active lease holder unless an explicit `--force` override is given.
  - Distinguish a retried `claim` by the *current* lease holder (idempotent refresh or distinct response) from a race lost to a rival worker (`LEASE_HELD`), and derive terminal/settled statuses from one canonical `state_machine` declaration in `kb.yaml` across `ready`, `blocked_by`, parent completion, and `lint`.
- **Fail-closed cache/lease DB & canonical lease scoping (`crates/fes2-engine/src/library.rs`):**
  - Remove silent fallback to `/tmp/fes2-cache` when `$XDG_CACHE_HOME/fes2` is unwritable (fail closed with a clear actionable error so sandboxed and unsandboxed agents never split-brain into separate lease databases).
  - Key active leases by canonical KB root rather than per-library/per-cwd cache hash so two libraries sharing the same KB cannot double-lease the same task.
- **Opt-in durable claim mode:**
  - Support durable on-disk claim recording (atomic frontmatter `assignee`/`status` CAS or `.kb/meta/` claim record) for workflows that require claims to survive cache rebuilds and remain visible in Git.

## Acceptance Criteria

- Attempting to claim an entry without `claimable` returns `PROTOCOL_NOT_BOUND`, and claiming a `done` or `blocked` item is refused cleanly.
- One worker cannot release, transition, or park an entry actively leased by a different worker without `--force`.
- Unwritable cache directories fail closed rather than falling back to `/tmp/fes2-cache`, and two libraries referencing the same canonical KB root share lease contention.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
