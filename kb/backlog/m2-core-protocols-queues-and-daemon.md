---
id: m2-core-protocols-queues-and-daemon
title: "M2: Compiled Protocols, WAL queue leases, role orient, path-scoped commit, REST+SSE, and MCP"
type: backlog_item
kind: epic
status: planned
milestone: M2
priority: high
effort: L
blocked_by:
  - m1-storage-patcher-and-core-cli
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
  - adr-0007
  - adr-0008
touches:
  - fes2-model
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tags:
  - milestone
  - protocols
  - queues
  - mcp
  - rest
---

# M2: Compiled Protocols, WAL queue leases, role `orient`, `commit`, REST+SSE, and MCP (Epic)

## Goal

Bring the multi-agent coordination substrate and standardized protocol query engine online cleanly by executing M2 in two phased milestones rather than one oversized drop:

1. **[[m2a-coordination-leases-orient-commit-mcp]]** — Multi-agent coordination core (`claimable` WAL TTL leases & queue verbs, full word-budgeted `orient --claim`, path-scoped `fes2 commit`, static MCP + bundled skills) and `[[adr-0008]]` primary-source epistemic enforcement + Proviso sweep ingest.
2. **[[m2b-protocols-query-algebra-and-rest-sse]]** — Generalized protocol table projections (`[[adr-0007]]`: `temporal`, unified `locatable` R\*Tree, `quantifiable`, `identifiable`, `synthesizing`), consolidated `idx_edge` graph topologies (`tree`/`dag`/`network`), dotted `WhereClause` query algebra, `fes2 artifact attach/verify`, and the loopback-hardened REST+SSE daemon (`fes2 serve`).

## Acceptance Criteria

- Both [[m2a-coordination-leases-orient-commit-mcp]] and [[m2b-protocols-query-algebra-and-rest-sse]] reach `status: done` with all conformance suites and zero-coaching hallway tests passing.
- Full end-to-end developer and investigative agent workflows pass cleanly across CLI, MCP, and REST+SSE without schema drift or `ADR-0006` budget violations.
