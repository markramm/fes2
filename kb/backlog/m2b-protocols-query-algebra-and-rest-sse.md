---
id: m2b-protocols-query-algebra-and-rest-sse
title: "M2b: Protocol table projections, graph topologies, dotted query algebra, artifact verify, and REST+SSE"
type: backlog_item
blocked_by:
  - m2a-coordination-leases-orient-commit-mcp
effort: L
kind: milestone
milestone: M2
priority: medium
rank: 0
status: planned
subtask_of: m2-core-protocols-queues-and-daemon
touches:
  - fes2-model
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0003
  - adr-0004
  - adr-0007
  - adr-0008
---

# M2b: Protocol table projections, graph topologies, dotted query algebra, artifact verify, and REST+SSE

## Goal

Deliver the generalized protocol table projections, unified `idx_edge` graph traversals, dotted `WhereClause` query algebra, non-Markdown artifact digest verification, and loopback-hardened REST+SSE daemon—with every additional compiled protocol gated on concrete real-world queries surfaced by `fes2 migrate --dry-run`.

## Scope

1. **Compiled Protocol Table Projections (`[[adr-0007]]`, `[[fes2-protocols]]`, `[[fes2-index]]`)**
   - `temporal` (`idx_temporal` half-open `[start_s, end_excl_s)` bounds + `i64::MAX` open-end + `precision`), `locatable` (`idx_location` + `idx_location_rtree` with Haversine post-filter & `normalized_address`), `quantifiable` (`idx_quantity` fixed-scale currency + `summable` extensive vs. rate separation + `as_of`/`period`/`denominator`, aliasing `financial`), `identifiable` (`idx_identifier` + `idx_alias`), `synthesizing` (`idx_hub_spoke`), and `verifiable` (`idx_verification` aligned to `[[adr-0008]]`).
2. **Unified `idx_edge` & Relation Topologies (`[[adr-0007]]` §3)**
   - Consolidate `idx_link` into `idx_edge` (`via_kb, via_id`, `epistemic_role`, `source_kind`), enforce `tree` (`parent: dst | src`) / `dag` / `network` invariants in `lint`, and implement bounded 2-column `UNION` / Rust BFS `graph.*` traversal + Tarjan SCC cycle detection.
3. **Standardized Dotted Query Algebra (`[[adr-0007]]` §4)**
   - Upgrade `QueryRequest` to structured `WhereClause { target, op, value }`, same-row tuple correlation for multi-clause protocols, `--sort`, and `QueryOutcome.aggregations` partitioned by `(unit, kind)`.
4. **Non-Markdown Artifact Commands (`[[adr-0008]]` §4)**
   - Configured external read-only archive roots (e.g., `$PROVISO_ARCHIVE`) + gitignored `.kb/artifacts/`, `fes2 artifact attach`, and `fes2 artifact verify` integrated into `fes2 lint`.
5. **Loopback-Hardened REST + SSE Daemon (`fes2 serve`, `[[adr-0003]]`)**
   - `127.0.0.1` listener enforcing `Host`/`Origin` checks, `0600` bearer token + `HttpOnly; SameSite=Strict` SSE cookie exchange (`/api/v2/events`), OS `notify` watcher refreshing SQLite watcher lease, and `/api/v2/*` JSON routes.

## Acceptance Criteria

- Multi-clause `quantifiable` queries (`quantifiable.kind=per_diem` + `quantifiable.value>=1000`) correlate strictly per projected row with zero false-positive entry matches or duplicated `QueryOutcome.total` counts.
- `graph.reachable`, `graph.descendants_of(<rel>)=<kb:id>`, and `graph.cycles` handle cyclic FTM networks with `connective` `via` temporal/epistemic joins in bounded time and memory.
- `fes2 artifact verify` catches both missing archived `sha256:` files and byte-tampered source PDFs/blobs.
- Loopback REST+SSE rejects non-loopback `Host`/`Origin` requests and streams live `.md` / `.kb/meta/` change notifications cleanly over SSE.
