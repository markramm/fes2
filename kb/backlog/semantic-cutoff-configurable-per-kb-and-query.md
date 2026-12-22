---
id: semantic-cutoff-configurable-per-kb-and-query
title: Make the semantic cutoff configurable per KB and per query
type: backlog_item
summary: Semantic search drops hits below a fixed 0.38 that no surface can change.
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: accepted
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - search
---

# Make the semantic cutoff configurable per KB and per query

## Problem

Semantic search drops every hit below a fixed cosine of 0.38 (`DEFAULT_TAU_COS`, `crates/fes2-index/src/semantic_embed.rs`). Nothing in the CLI, `kb.yaml` or MCP can change it. On a project KB, two reasonable questions returned `total=0` although the answer was there. The measurements are in [[semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank]].

## Decision (2026-12-22)

Split from [[semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank]] and accepted for M4. It does not block v0.1.0. Everything else in that ticket is deferred to M5.

## Scope

- Set the cutoff per KB in `kb.yaml` (`search.semantic.min_score`) and per query (`--min-score`, and the same argument over MCP and HTTP). The query value wins.
- Report the cutoff that was used in the reply's `filters`.
- Keep 0.38 as the default.

## Acceptance Criteria

- The cutoff can be set per KB and per query, and each reply reports the one used.
- A test shows a hit below 0.38 appearing when the cutoff is lowered.
- With nothing set, results are unchanged.
- A cutoff outside the range of a cosine score is refused with a clear error.
- `docs/kb-yaml-reference.md` and `docs/json-contracts.md` describe the setting.
