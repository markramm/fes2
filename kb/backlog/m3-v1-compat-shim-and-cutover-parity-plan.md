---
id: m3-v1-compat-shim-and-cutover-parity-plan
title: "M3.x: Evaluate v1 CLI/MCP compatibility shim, plugin-hook escape hatches, and ADR-to-code status alignment"
type: backlog_item
summary: "Record native FeS2 CLI/MCP cutover (no v1 compatibility shim), document extension boundaries for imperative v1 plugin hooks not expressible in kb.yaml v2, and reconcile ADR/design docs with implemented crates/ behavior."
kind: feature
status: accepted
milestone: M3
priority: medium
effort: S
rank: 23
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
touches:
  - fes2-model
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - cutover
  - compat
  - docs
  - p1
---

# M3.x: Evaluate v1 CLI/MCP compatibility shim, plugin-hook boundaries, and ADR-to-code alignment

## Goal

Ensure existing multi-KB skill suites and external operator UIs have a clear, low-risk incremental cutover path without stalling daily production operations, and keep `kb/design.md` and `kb/adrs/` honest about what is shipped in `crates/` versus planned on the backlog.

## Scope

- **v1 CLI/MCP compatibility shim vs. lockstep rewrite evaluation:**
  - Evaluate providing an opt-in v1 compatibility facade (supporting legacy subcommands/flags such as `search`, `list-entries`, `task list|claim|update|create|get`, `backlinks`, `qa`, and `index sync` no-op with v1-compatible JSON shapes) versus rewriting all downstream skill scripts and operator UIs in lockstep.
  - Record the concrete decision, cutover sequence, and rollback criteria.
- **Imperative v1 plugin rule escape hatches:**
  - Document the clean adapter/extension boundary for imperative legacy plugin behaviors that declarative `kb.yaml` v2 intentionally omits (create-only schema version stamping, title-derived field classification, cross-entry packet satisfaction checks, and domain-specific export/import pipelines).
- **ADR & `design.md` status alignment:**
  - Audit `kb/design.md` and `kb/adrs/0001`–`0010` against actual `crates/` behavior so every surface, watcher, search, and protocol capability clearly distinguishes shipped implementation from planned/proposed work.

## Acceptance Criteria

- A written design decision records whether a v1 CLI/MCP compatibility shim is built or bypassed in favor of lockstep consumer updates, with an explicit test plan for downstream skill suites.
- Imperative v1 plugin workflows have documented FeS2-native equivalents or external adapter contracts.
- `kb/design.md` and `kb/adrs/` accurately distinguish implemented `crates/` behavior from planned backlog items, and `fes lint` passes cleanly.

## Settled Decision

Downstream consumers and automation are cutting over directly to native FeS2 CLI and MCP contracts, so no v1 CLI/MCP compatibility shim will be built. Remaining work covers documenting extension/adapter boundaries for imperative legacy plugin behaviors and reconciling `kb/design.md` and `kb/adrs/` with shipped `crates/` behavior.
