---
id: m2b-5-collection-store-backends
title: "M2b-5: CollectionStore trait and sqlite / log_stream per-KB backends"
type: backlog_item
summary: "Extract the CollectionStore storage seam and implement sqlite and log_stream backends alongside markdown_dir, indexing into the shared FTS5, protocol, and epistemic engine."
blocked_by:
  - m2b-1-protocol-table-projections
effort: S
kind: feature
milestone: M2
priority: medium
rank: 40
status: proposed
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0009
tags:
  - m2b
  - storage
  - backends
---

# M2b-5: CollectionStore trait and sqlite / log_stream per-KB backends

## Goal

Decouple engine collection access behind a pluggable `CollectionStore` trait and ship concrete `sqlite` and `log_stream` backends alongside `markdown_dir` ([[adr-0009]] §1–§2).

## Scope

- Extract the `CollectionStore` trait and preserve `markdown_dir` as the default zero-regression implementation.
- Implement concrete `sqlite` and `log_stream` store backends selectable per KB in `.fes2-library.toml`, indexing their records into the shared FTS5, protocol projection, and epistemic engines.
- Support mixed libraries combining `markdown_dir`, `sqlite`, and `log_stream` collections across `query`, `neighbors`, and `depends_on` truth propagation.

## Acceptance Criteria

- Mixed-store libraries run cross-KB queries and `depends_on` epistemic propagation seamlessly across `markdown_dir`, `sqlite`, and `log_stream` collections.
