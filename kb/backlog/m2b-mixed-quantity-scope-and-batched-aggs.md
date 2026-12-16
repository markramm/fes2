---
id: m2b-mixed-quantity-scope-and-batched-aggs
title: Clarify mixed scoped/unscoped quantifiable correlation and batch aggregation SQL
type: backlog_item
summary: "Decide/implement cross-slot vs OR semantics for mixed quantifiable predicates, batch aggregation queries for large corpora, and support cardinal coordinate suffixes in locatable.within."
effort: S
kind: refactor
milestone: M2
priority: low
rank: 10
status: accepted
touches:
  - fes2-index
tracks:
  - adr-0007
tags:
  - m2b
  - query
  - performance
subtask_of: m2b-protocols-query-algebra-and-rest-sse
---

# Clarify mixed scoped/unscoped quantifiable correlation and batch aggregation SQL

## Goal

Resolve the edge semantics when mixing slot-scoped (`quantifiable.<slot>.*`) and unscoped (`quantifiable.*`) predicates, reduce SQLite query round-trips in `compute_quantity_aggregations` on large corpora, and accept cardinal coordinate suffixes in `locatable.within`.

## Scope

- Clarify and implement whether an unscoped `quantifiable.*` filter acts as an independent `OR` group or a shared constraint across slotted `quantifiable.<slot>.*` groups during sorting and aggregation.
- Batch per-entry `compute_quantity_aggregations` lookups into a single chunked SQL query (`kb IN` / temp table) to avoid N+1 query overhead on multi-thousand-entry corpora.
- Accept cardinal suffixes (e.g. `179.95E`, `18.14S`) alongside signed decimal degrees in `locatable.within`.

## Acceptance Criteria

- Mixed slotted + unscoped `quantifiable` aggregation and sort semantics are explicitly specified and verified by unit tests.
- Large-corpus quantity aggregation uses batched SQL queries without changing `QuantityAggregation` output.
- `locatable.within` parses cardinal N/S/E/W suffixes accurately and rejects invalid directions with `InvalidArgument`.
