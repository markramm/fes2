---
id: m2b-2-dotted-query-algebra-and-aggregations
title: "M2b-2: Structured dotted WhereClause query algebra, tuple correlation, and unit-partitioned aggregations"
type: backlog_item
summary: "Upgrade QueryRequest to structured WhereClause predicates over protocol tables with same-row tuple correlation, projected --sort, and (unit, kind)-partitioned aggregations."
blocked_by:
  - m2b-1-protocol-table-projections
effort: S
kind: feature
milestone: M2
priority: high
rank: 2
status: accepted
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0007
tags:
  - m2b
  - query
  - protocols
---

# M2b-2: Structured dotted WhereClause query algebra, tuple correlation, and unit-partitioned aggregations

## Goal

Upgrade `QueryRequest` to evaluate dotted `WhereClause { target, op, value }` predicates directly against projected protocol tables with strict same-row tuple correlation and safe unit-partitioned aggregations ([[adr-0007]] §4).

## Scope

- Support structured dotted `WhereClause` predicates in CLI (`--where`), MCP `kb_query`, and HTTP `/api/v2/rpc`, including temporal interval overlap and spatial `within` operators.
- Correlate multiple clauses targeting the same protocol row (`quantifiable.kind=per_diem` + `quantifiable.value>=1000`) strictly per projected row with zero false-positive entry matches or duplicated `QueryOutcome.total` counts.
- Support `--sort` on projected protocol columns and expose `QueryOutcome.aggregations` partitioned by `(unit, kind)`, excluding non-`summable` rates.

## Acceptance Criteria

- Multi-clause `quantifiable` queries correlate strictly per row with exact `QueryOutcome.total` and `(unit, kind)`-partitioned `aggregations`.
- CLI, MCP, and HTTP RPC share the same `WhereClause` semantics with full integration coverage.
