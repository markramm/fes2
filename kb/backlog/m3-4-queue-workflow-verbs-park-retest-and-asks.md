---
id: m3-4-queue-workflow-verbs-park-retest-and-asks
title: "M3.4: Complete queue & workflow verbs (pull-next, check-ready, submit, review, oldest, park/retest-due, absorb, typed asks, transition history)"
type: backlog_item
summary: "Deliver remaining ADR-0003 queue inspection and action verbs (pull-next, check-ready, submit, review, review-queue, oldest, park/retest-due, asks, absorb) plus structured transition history across CLI, RPC, and MCP."
effort: M
kind: feature
milestone: M3
priority: high
rank: 7
status: in_progress
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0002
  - adr-0003
  - adr-0005
tags:
  - m3
  - queue
  - workflow
  - coordination
---

# M3.4: Complete queue & workflow verbs (`pull-next`, `check-ready`, `submit`, `review`, `oldest`, `park`/`retest-due`, `absorb`, typed asks, transition history)

## Goal

Ship the full daily-driver queue and conductor coordination surface across CLI, HTTP RPC, and MCP so software backlogs, research conductors, and human-attention UIs operate without ad-hoc shell/Python wrappers.

## Scope

- **One-call queue execution (`fes2-engine`, `fes2-surfaces`):**
  - `queue pull-next` — atomically select and lease the top-ranked unblocked ready item (optional profile context load).
  - `queue check-ready <id>` — diagnose exact blockers (`proposed`, leased by worker + TTL remaining, unresolved `blocked_by`, or missing ready gate).
  - `queue submit <id>` — transition to `review_state`, append `work_log`, and release active worker lease atomically.
  - `queue review <id> --approve | --request-changes --reason ...` — record `MetaKind::Review`, enforce `reason_required`, and transition cleanly.
  - `queue review-queue` — list entries in `review_state` with open lease and blocker context.
- **Anti-starvation, parking, absorption, and typed asks:**
  - `queue oldest` — age-ordered open ready items preventing starvation.
  - `queue park <id> --awaiting <who-or-reason> [--retest-after DATE]` and `queue retest-due [--undated]`.
  - `queue asks [--for NAME] [--kind KIND]` — query typed human-attention asks without heuristic title parsing.
  - `queue absorb <id> --note ...` — record `MetaKind::Absorption` in `.kb/meta/` without mutating the entry `.md` `mtime`.
- **Structured transition history:** Append structured `{from, to, ts, actor, reason}` `data` on state transitions to enable cycle-time and queue-aging views.

## Acceptance Criteria

- All new `queue` inspection and action verbs work identically across CLI, `POST /api/v2/rpc`, and static MCP (`queue_inspect` / `queue_act`) without breaking the 15-tool contract or `readOnlyHint` separation.
- Multi-worker concurrent `pull-next` stress tests prove single-winner WAL leasing (`CLAIM_LOST` exit `4` on losers), `absorb` preserves target `.md` `mtime`, and `retest-due --undated` catches unscheduled parks.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
