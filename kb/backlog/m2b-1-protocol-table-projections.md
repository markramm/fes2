---
id: m2b-1-protocol-table-projections
title: "M2b-1: Compiled protocol table projections (temporal, locatable R*Tree, quantifiable, identifiable, synthesizing)"
type: backlog_item
summary: "Project temporal, locatable (R*Tree), quantifiable/financial, identifiable, synthesizing, and verifiable protocol slots into derived SQLite tables during sync with ReadScope filtering."
effort: S
kind: feature
milestone: M2
priority: high
rank: 1
status: accepted
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-protocols
  - fes2-index
  - fes2-engine
tracks:
  - adr-0002
  - adr-0007
  - adr-0008
  - adr-0010
tags:
  - m2b
  - protocols
  - index
---

# M2b-1: Compiled protocol table projections (temporal, locatable R*Tree, quantifiable, identifiable, synthesizing)

## Goal

Project declared `temporal`, `locatable`, `quantifiable`/`financial`, `identifiable`, `synthesizing`, and `verifiable` protocol bindings into normalized SQLite index tables during incremental `sync` and rebuilds ([[adr-0007]]).

## Scope

- `temporal` -> `idx_temporal` with half-open `[start_s, end_excl_s)` bounds, `i64::MAX` open-end semantics, and `precision`.
- `locatable` -> `idx_location` + `idx_location_rtree` with Haversine post-filter support and `normalized_address`.
- `quantifiable` (aliasing `financial`) -> `idx_quantity` with fixed-scale integer currency/quantity representation, `summable` extensive vs. rate separation, and `as_of`/`period`/`denominator`.
- `identifiable` -> `idx_identifier` + `idx_alias`; `synthesizing` -> `idx_hub_spoke`; `verifiable` -> `idx_verification` aligned to [[adr-0008]].
- Enforce explicit `ReadScope` on every projected table reader and cover incremental sync vs. full rebuild oracle parity.

## Acceptance Criteria

- Syncing a multi-KB library populates all 6 projected protocol tables deterministically across both incremental `sync` and fresh rebuilds.
- Queries over projected protocol tables filter strictly by `ReadScope` before counting or returning hits.
