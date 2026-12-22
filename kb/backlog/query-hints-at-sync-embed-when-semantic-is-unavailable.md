---
id: query-hints-at-sync-embed-when-semantic-is-unavailable
title: "Hint at `fes sync --embed` when lexical results are weak and no embeddings exist"
type: backlog_item
summary: Weak lexical results give no sign that semantic search exists and needs embeddings.
effort: S
kind: feature
priority: low
rank: 0
status: deferred
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - cli
  - hallway-friction
milestone: M5
subtask_of: m4-editor-lsp-and-polish
blocked_by:
  - semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank
---

# `fes query` mentions `fes sync --embed` when results are weak and no embeddings exist

## Decision (2026-12-22)

Deferred to M5. The hint needs a definition of "few or weak" results, which depends on [[semantic-search-calibrate-on-real-kbs-cutoff-fusion-rerank]].

## Problem

Semantic and hybrid search need embeddings, which only `fes sync --embed` creates. A lexical query that finds little gives no sign that the option exists. For example, `fes query 'why do agents stall waiting for work'` on the ecosystem KB returned one hit, and its reply says nothing about embeddings. A first-time user concludes that the KB has no answer.

## Scope

- When a lexical query returns few or weak results and the searched KB has no embeddings, add one hint that names `fes sync --embed` and `--mode hybrid`.
- Stay silent when embeddings exist, when the build lacks the `semantic` feature, and when the query only filters fields.
- Define "few or weak" from the reply's existing signals. `match_verdict` alone is not enough: the example above was reported as `strong`.

## Acceptance Criteria

- A weak lexical result on a KB without embeddings carries the hint in both JSON and text output.
- No hint appears in the three silent cases above, and tests cover each.
- The hint never appears in `--ids` or `--jsonl` output, which scripts read.
- The MCP reply names the MCP equivalent instead of the CLI command.
