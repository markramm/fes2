---
id: m4-opspec-single-registry-and-index-dep-closure
title: "M4: Single OpSpec registry, materialized idx_dep_closure, and QueueItem.content_hash"
type: backlog_item
summary: "Unify CLI/MCP/schema.json under one OpSpec registry, materialize idx_dep_closure and read-only pack epistemic handling, and expose QueueItem.content_hash via kb_generation."
effort: L
kind: refactor
milestone: M5
priority: medium
rank: 0
status: deferred
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0008
  - adr-0009
tags:
  - m4
  - architecture
  - refactor
---

# M4: Single `OpSpec` registry, materialized `idx_dep_closure`, and `QueueItem.content_hash`

## Decision (2026-12-22)

Items 1 to 3 are deferred to M5. The write-safety audit that was item 4 moved to [[durable-claim-rollback-can-overwrite-a-concurrent-edit]], which is accepted for M4.

## Status (checked 2026-12-21, main @ 927d761)

Items 1 to 3 are not started: there is no `OpSpec`, `idx_dep_closure` or `kb_generation` in `crates/`, and `QueueItem` has no `content_hash`.

## Goal

Promote the remaining unshipped core architecture items tracked in `kb-fes2-ecosystem:fes2-upstream-opspec-protocol-and-epistemic-index` into `fes2/kb` so they are directly actionable on the `fes2` board:

1. **Single-source `OpSpec` registry:** Unify `define_request_enum!`, `HINTS_JSON`, `mcp_schemas.rs`, `mcp_write_schemas.rs`, `cli_args.rs`, and `GET /api/v2/schema.json` under one declarative operation descriptor registry so CLI, HTTP RPC, and MCP schemas cannot drift.
2. **Materialized `idx_dep_closure` & reference-pack epistemic presentation:** Unify transitive epistemic propagation onto an incrementally maintained `idx_dep_closure` table, and avoid stamping misleading `[unverified]` badges on external `read_only: true` reference packs (such as `seam` packs declaring `pack:`) that intentionally omit `.kb/meta/`.
3. **Read-session generation & `QueueItem.content_hash`:** Stamp `idx_entry.content_hash` and a monotonic `kb_generation` in SQLite, and expose `content_hash` on `QueueItem` to eliminate N+1 `get` round-trips in downstream UIs and companion CLIs.

## Acceptance Criteria

- `/api/v2/schema.json`, CLI, HTTP RPC, and MCP schemas derive from one `OpSpec` source of truth, verified by a cross-surface contract test.
- Transitive epistemic evaluation queries a single materialized `idx_dep_closure` path, and `read_only: true` reference packs do not display misleading `[unverified]` noise.
- `QueueItem` includes `content_hash` populated from `idx_entry` without extra disk reads per row.
