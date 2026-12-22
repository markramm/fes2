---
id: m4-opspec-single-registry-and-index-dep-closure
title: "M4: Single OpSpec registry, materialized idx_dep_closure, QueueItem.content_hash, and CAS write-through audit"
type: backlog_item
summary: "Unify CLI/MCP/schema.json under one OpSpec registry, materialize idx_dep_closure and read-only pack epistemic handling, expose QueueItem.content_hash via kb_generation, and audit ops_queue_write_through.rs against CAS."
effort: L
kind: refactor
milestone: M4
priority: medium
rank: 0
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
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

# M4: Single `OpSpec` registry, materialized `idx_dep_closure`, `QueueItem.content_hash`, and CAS write-through audit

## Status (checked 2026-12-21, main @ 927d761)

Items 1 to 3 are not started: there is no `OpSpec`, `idx_dep_closure` or `kb_generation` in `crates/`, and `QueueItem` has no `content_hash`. For item 4, `ops_queue_write_through.rs` already writes claims through `exec_patch_locked`; the audit still has to cover its rollback path, which restores the original bytes with `atomic_write_bytes`.

## Goal

Promote the remaining unshipped core architecture items tracked in `kb-fes2-ecosystem:fes2-upstream-opspec-protocol-and-epistemic-index` into `fes2/kb` so they are directly actionable on the `fes2` board:

1. **Single-source `OpSpec` registry:** Unify `define_request_enum!`, `HINTS_JSON`, `mcp_schemas.rs`, `mcp_write_schemas.rs`, `cli_args.rs`, and `GET /api/v2/schema.json` under one declarative operation descriptor registry so CLI, HTTP RPC, and MCP schemas cannot drift.
2. **Materialized `idx_dep_closure` & reference-pack epistemic presentation:** Unify transitive epistemic propagation onto an incrementally maintained `idx_dep_closure` table, and avoid stamping misleading `[unverified]` badges on external `read_only: true` reference packs (such as `seam` packs declaring `pack:`) that intentionally omit `.kb/meta/`.
3. **Read-session generation & `QueueItem.content_hash`:** Stamp `idx_entry.content_hash` and a monotonic `kb_generation` in SQLite, and expose `content_hash` on `QueueItem` to eliminate N+1 `get` round-trips in downstream UIs and companion CLIs.
4. **CAS write-through boundary audit:** Audit `ops_queue_write_through.rs` so any durable frontmatter write-through passes strictly through the byte-preserving CAS patcher rather than mutating `.md` files outside the CAS boundary.

## Acceptance Criteria

- `/api/v2/schema.json`, CLI, HTTP RPC, and MCP schemas derive from one `OpSpec` source of truth, verified by a cross-surface contract test.
- Transitive epistemic evaluation queries a single materialized `idx_dep_closure` path, and `read_only: true` reference packs do not display misleading `[unverified]` noise.
- `QueueItem` includes `content_hash` populated from `idx_entry` without extra disk reads per row.
- All durable claim/queue writes pass through the byte-preserving CAS write path, verified by unit and integration tests.
