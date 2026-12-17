---
id: m3-daemon-notify-watcher-and-concurrent-wal-readers
title: "M3.x: Replace daemon 250ms sync polling with OS notify watcher and concurrent SQLite WAL readers"
type: backlog_item
summary: "Replace sync_watch_loop's 250ms full sync_all polling under a single session mutex with debounced OS notify file watching and concurrent read-only SQLite WAL readers alongside serialized writes."
kind: feature
status: planned
milestone: M3
priority: medium
effort: M
rank: 24
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0003
  - adr-0009
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - daemon
  - performance
  - watch
  - sqlite
---

# M3.x: Replace daemon 250ms sync polling with OS `notify` watcher and concurrent SQLite WAL readers

## Goal

Eliminate continuous 250ms `sync_all()` polling and single-mutex read contention inside `fes2 serve` so large multi-KB libraries stay reactive under connected UIs, MCP clients, and concurrent worker loops.

## Scope

- **Debounced OS `notify` filesystem watcher (`fes2-surfaces`, `fes2-engine`):**
  - Replace `sync_watch_loop`'s 250ms full `sess.sync_all()` loop in `crates/fes2-surfaces/src/daemon.rs` with debounced OS `notify` events scoped to changed `.md`, `.kb/meta/`, and `kb.yaml` paths, backed by a low-frequency reconciliation fallback or explicit `fes sync`.
  - Continue broadcasting `fs.synced` SSE events when files are indexed or removed.
- **Concurrent WAL read path (`fes2-index`, `fes2-engine`, `fes2-surfaces`):**
  - Separate concurrent read-only SQLite WAL connections from the serialized write coordinator so read requests (`query`, `get`, `orient`, `neighbors`, `schema`, `queue_board`, `queue_ready`) do not block behind filesystem syncs or writes.

## Acceptance Criteria

- External edits to tracked `.md` or `.kb/meta/` files trigger debounced incremental sync and emit `fs.synced` SSE events without 250ms full-library polling.
- Concurrent read-during-write integration tests on a multi-KB fixture confirm WAL reads complete without waiting behind serialized write locks.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
