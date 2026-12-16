---
id: m2b-3-unified-idx-edge-topologies-and-graph-queries
title: "M2b-3: Unified idx_edge, tree/dag/network topology lint, and bounded graph.* traversals"
type: backlog_item
summary: "Consolidate idx_link into ReadScope-enforced idx_edge with via/epistemic metadata, lint tree/dag/network invariants, and implement graph.reachable, graph.descendants_of, and Tarjan SCC graph.cycles."
blocked_by:
  - m2b-2-dotted-query-algebra-and-aggregations
effort: S
kind: feature
milestone: M2
priority: high
rank: 3
status: accepted
subtask_of: m2b-protocols-query-algebra-and-rest-sse
touches:
  - fes2-model
  - fes2-index
  - fes2-protocols
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0007
  - adr-0010
tags:
  - m2b
  - graph
  - lint
---

# M2b-3: Unified idx_edge, tree/dag/network topology lint, and bounded graph.* traversals

## Goal

Consolidate graph links into `idx_edge`, enforce relation topology contracts during `fes lint`, and expose bounded multi-hop `graph.*` query predicates ([[adr-0007]] §3).

## Scope

- Unify `idx_link` into `idx_edge` carrying `via_kb`, `via_id`, `epistemic_role`, and `source_kind`, enforcing `ReadScope` on every hop.
- Validate declared relation topologies in `fes lint`: `tree` (`parent: dst | src`), `dag`, and `network` invariants.
- Implement bounded 2-column `UNION` / Rust BFS traversals for `graph.reachable`, `graph.descendants_of(<rel>)=<kb:id>`, and Tarjan SCC `graph.cycles`.

## Acceptance Criteria

- `graph.reachable`, `graph.descendants_of`, and `graph.cycles` handle cyclic networks with `connective` `via` metadata in bounded time and memory while honoring `ReadScope`.
- `fes lint` catches cycles or multi-parent violations on `dag`/`tree` relations.
