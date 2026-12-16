---
id: m2-core-protocols-queues-and-daemon
title: "M2: Compiled Protocols, WAL queue leases, role orient, path-scoped commit, daemon service, and MCP"
type: backlog_item
kind: epic
status: planned
milestone: M2
priority: high
effort: L
blocked_by:
  - m2b-protocols-query-algebra-and-rest-sse
tracks:
  - adr-0002
  - adr-0003
  - adr-0005
  - adr-0007
  - adr-0008
  - adr-0009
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
  - daemon
rank: 13
---

# M2: Compiled Protocols, WAL queue leases, role `orient`, `commit`, daemon service, and MCP (Epic)

## Goal

Bring the multi-agent coordination substrate, shared daemon service layer, standardized protocol query engine, and layered artifact/storage seams online cleanly by executing M2 in two phased milestones:

1. **[[m2a-coordination-leases-orient-commit-mcp]] (Done)** — Service daemon foundation (`fes2 serve` with Unix socket/loopback REST+SSE, Streamable HTTP `/mcp` + stdio MCP, serialized write queue, wire-serializable `Request`/tagged envelope, `Principal` context, local CLI auto-client with direct WAL fallback), `claimable` WAL TTL leases & queue verbs, full word-budgeted `orient --claim`, path-scoped `fes2 commit`, bundled skills, and `[[adr-0008]]` primary-source epistemic enforcement + Proviso sweep ingest (including post-merge hallway friction polish).
2. **[[m2b-protocols-query-algebra-and-rest-sse]] (In Progress — 3/6 core slices shipped)** — Decomposed into 6 `S`-sized vertical slices: [[m2b-1-protocol-table-projections]] (**Done**), [[m2b-2-dotted-query-algebra-and-aggregations]] (**Done**), [[m2b-3-unified-idx-edge-topologies-and-graph-queries]] (**Done**), [[m2b-4-layered-artifacts-and-proviso-ingest]] (**Ready**), [[m2b-5-collection-store-backends]] (**Ready**), and [[m2b-6-remote-daemon-client-and-retention-lint]] (**Planned**, blocked on M2b-5), plus 3 accepted M2b polish/refactor follow-ups (and 1 proposed follow-up).

## Acceptance Criteria

- Both [[m2a-coordination-leases-orient-commit-mcp]] and [[m2b-protocols-query-algebra-and-rest-sse]] reach `status: done` with all conformance suites and zero-coaching hallway tests passing.
- Full end-to-end developer and investigative agent workflows pass cleanly across CLI, MCP, REST+SSE daemon, and remote client mode without schema drift or `ADR-0006` budget violations.
