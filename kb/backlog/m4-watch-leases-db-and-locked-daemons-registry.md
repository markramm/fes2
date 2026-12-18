---
id: m4-watch-leases-db-and-locked-daemons-registry
title: "M4: Watch leases.db in daemon_watch.rs and move locked daemons.json registration into fes serve"
type: backlog_item
summary: "Close CLI/MCP-to-daemon SSE lease split-brain by watching leases.db in daemon_watch.rs, register fes serve atomically in daemons.json via ConfigWriteLock, and auto-route CLI calls."
effort: S
kind: bug
milestone: M4
priority: high
rank: 0
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0009
tags:
  - m4
  - daemon
  - leases
  - convergence-review
---

# M4: Watch `leases.db` in `daemon_watch.rs` and move locked `daemons.json` registration into `fes serve`

## Problem

Convergence Review #1 (`kb-fes2-ecosystem:2026-12-18-convergence-review-stealth-sw-dev-loop`) identified two live local-daemon coordination bugs:

1. **CLI/MCP-to-daemon SSE lease split-brain (`fes2-surfaces/src/daemon_watch.rs`):** `daemon_watch.rs` watches KB Markdown/meta directories via OS `notify`, but does not watch `~/.cache/fes2/leases.db` (or `leases.db-wal`). When a CLI or stdio MCP agent claims, heartbeats, or releases a lease directly against SQLite, a running `fes serve` daemon misses emitting `lease.changed` SSE events until an unrelated file edit or fallback tick occurs.
2. **Competing unregistered daemons:** Downstream tools (`touchstone`, `lodestone`) spawn separate `fes serve` instances on the same repository because `daemons.json` lifecycle and atomic locking live outside `fes serve`, and CLI commands do not auto-discover a running daemon via `daemons.json` unless `FES2_DAEMON_SOCKET` is manually exported.

## Scope

1. Watch the active `leases.db` / WAL path (or shared cache dir) in `daemon_watch.rs` and emit debounced `lease.changed` SSE events when CLI/MCP processes mutate leases out-of-band.
2. Register and deregister running `fes serve` instances atomically inside `daemons.json` using `ConfigWriteLock` (`fes2-engine/src/fs_lock.rs`), pruning stale dead-PID entries on startup.
3. Allow CLI read/write commands to auto-route through a live matching Unix-socket daemon from `daemons.json` (with explicit `--no-daemon` opt-out and zero silent fallback across library boundaries).

## Acceptance Criteria

- Claiming or releasing a lease via CLI `fes queue claim` emits a `lease.changed` SSE event on a live `fes serve` instance within `<250ms` with no `.md` file edits.
- Starting `fes serve` writes a locked, PID-verified entry into `daemons.json` and cleans it up cleanly on graceful shutdown.
- Regression tests cover out-of-band CLI lease SSE delivery and concurrent `daemons.json` registration without race corruption.
