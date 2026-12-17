---
id: m4-graph-snapshot-rpc-and-stage0-virtual-vaults
title: "M4: Single-call graph.subgraph/snapshot RPC and Stage-0 virtual vault attach (VaultOpen/VaultClose)"
type: backlog_item
summary: Add single-call graph.subgraph / graph.snapshot (+ premises/dependents) RPC for visual DAG/case maps and support dynamic Stage-0 virtual vault attach without writing kb.yaml into plain Markdown folders.
effort: M
kind: feature
milestone: M5
priority: medium
rank: 2
status: proposed
subtask_of: m4-editor-lsp-and-polish
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0003
  - adr-0007
tags:
  - m4
  - graph
  - daemon
  - stage0
  - macos
  - ui
blocked_by:
  - m4-http-ui-surface-batch-cors-sse-replay-and-schema
---

# M4: Single-call `graph.subgraph`/`snapshot` RPC and Stage-0 virtual vault attach

## Goal

Eliminate N+1 graph hydration in visual project/case UIs and allow native desktop apps to open any plain folder of Markdown files (including existing Obsidian vaults) dynamically without modifying the user's folder on disk.

## Scope

- **Single-call graph snapshot & subgraph (`fes2-model`, `fes2-index`, `fes2-engine`):**
  - Add bounded `graph.snapshot` / `graph.subgraph` (plus `graph.premises` / `graph.dependents` filtering by `kb`, `entry_type`, `relation`, `depth`, and `max_nodes`) returning `{ nodes, edges, truncated }` in one `ReadScope`-enforced query.
- **Stage-0 virtual vaults & dynamic attach (`fes2-engine`, `fes2-surfaces`):**
  - Allow opening a plain Markdown directory in Stage-0 mode using an in-memory default schema without creating `kb.yaml` inside the folder, and add local-admin `VaultOpen` / `VaultClose` daemon RPCs so desktop apps can switch or attach vaults dynamically.

## Acceptance Criteria

- `graph.subgraph` returns bounded nodes and edges in a single SQL-backed call respecting `ReadScope`.
- Opening a plain Markdown folder in Stage-0 mode indexes, searches, and edits entries while leaving zero `kb.yaml` or `.kb/` debris unless explicitly opted in.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
