---
id: m3-query-exclusions-filter-transparency-batch-and-outline
title: "M3.x: Query exclusions, filter/truncation transparency, CLI query --batch, and get --outline"
type: backlog_item
summary: "Add --exclude-type/--exclude-tag/--exclude-kb filters, surface filters_applied/filters_dropped and chunk-truncation signals on query responses, support single-process CLI fes query --batch, and add cheap fes get --outline heading/block maps."
effort: M
kind: feature
milestone: M3
priority: medium
rank: 26
status: accepted
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0004
tags:
  - m3
  - search
  - agent-ux
  - cli
---

# M3.x: Query exclusions, filter/truncation transparency, CLI `query --batch`, and `get --outline`

## Goal

Eliminate common agent search blind spots on large multi-type KBs where bookkeeping/workflow entries dominate results, silent filter drops mislead callers, repeated semantic queries pay cold-start overhead, and large entries waste context tokens.

## Scope

- **Negative/exclusion filters (`fes2-model`, `fes2-index`, `fes2-surfaces`):**
  - Add `--exclude-type`, `--exclude-tag`, and `--exclude-kb` to `QueryRequest`, CLI `fes query`, HTTP `/api/v2/rpc`, and MCP `kb_query`.
- **Filter & truncation transparency (`fes2-model`, `fes2-index`):**
  - Surface explicit `filters_applied`, `filters_dropped`, and `truncated_by` / `body_truncated_by_model` fields on query responses so callers know whenever a filter was ignored or a semantic passage hit token/chunk limits.
- **Single-process CLI batch queries (`fes2-surfaces`):**
  - Add `fes query --batch` (reading newline-delimited queries or JSON specs from stdin) so multi-query agent sweeps amortize ONNX embedding/reranker initialization in one process.
- **Cheap entry outlines (`fes2-engine`, `fes2-surfaces`):**
  - Add `fes get <id> --outline` returning heading hierarchy, line spans, and `^block-id` anchors without emitting the full body, enabling targeted `fes section` follow-up reads on 30KB+ files.

## Acceptance Criteria

- Exclusion filters exclude matching types, tags, and KBs across lexical, semantic, and hybrid modes.
- Query JSON responses accurately report `filters_applied`/`filters_dropped` and chunk-truncation indicators.
- `fes query --batch` executes multiple queries in a single process, and `fes get --outline` returns heading/block spans cleanly across CLI and MCP.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
