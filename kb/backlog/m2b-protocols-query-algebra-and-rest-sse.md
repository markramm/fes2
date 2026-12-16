---
id: m2b-protocols-query-algebra-and-rest-sse
title: "M2b: Protocol projections, graph topologies, CollectionStore backends, layered artifacts, and remote daemon"
type: backlog_item
blocked_by:
  - m2b-4-layered-artifacts-and-proviso-ingest
  - m2b-5-collection-store-backends
  - m2b-6-remote-daemon-client-and-retention-lint
effort: L
kind: milestone
milestone: M2
priority: high
rank: 12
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
  - adr-0009
  - adr-0010
---

# M2b: Protocol projections, graph topologies, `CollectionStore` backends, layered artifacts, and remote daemon

## Goal

Deliver generalized protocol table projections, unified `idx_edge` graph traversals, dotted `WhereClause` query algebra, layered non-Markdown artifacts and log sources (with Proviso auto-ingest), pluggable per-KB `CollectionStore` backends beyond `.md`-in-Git, and shared-server `FES2_URL` remote client mode.

## Scope

Decomposed into 6 vertical slices (core `ReadScope`, default `AllowAll` `Authorizer` seams, and `SseEvent.kb` filtering from original item #6 already shipped on `main` in M2a/Wave 1):

1. **[[m2b-1-protocol-table-projections]] (Done)** (`[[adr-0007]]`, `[[fes2-protocols]]`, `[[fes2-index]]`) — `idx_temporal`, `idx_location` + `idx_location_rtree`, `idx_quantity` (aliasing `financial`), `idx_identifier` + `idx_alias`, `idx_hub_spoke`, `idx_verification`, and `ReadScope` enforcement on all projected table reads.
2. **[[m2b-2-dotted-query-algebra-and-aggregations]] (Done)** (`[[adr-0007]]` §4) — Structured `WhereClause` predicates, same-row tuple correlation, projected `--sort`, and `(unit, kind)`-partitioned `QueryOutcome.aggregations`.
3. **[[m2b-3-unified-idx-edge-topologies-and-graph-queries]] (Done)** (`[[adr-0007]]` §3) — Unified `idx_edge`, `tree`/`dag`/`network` topology `lint`, and bounded `graph.reachable`, `graph.descendants_of`, and Tarjan SCC `graph.cycles`.
4. **[[m2b-4-layered-artifacts-and-proviso-ingest]] (Ready)** (`[[adr-0008]]` §4, `[[adr-0009]]` §3) — External archive roots + `.kb/artifacts/`, `fes artifact attach/attach-layer/ingest/verify`, `line:N` locators, and `layer_hash` staleness invalidation.
5. **[[m2b-5-collection-store-backends]] (Ready)** (`[[adr-0009]]` §1–§2) — `CollectionStore` trait extraction plus concrete `sqlite` and `log_stream` per-KB backends alongside `markdown_dir`.
6. **[[m2b-6-remote-daemon-client-and-retention-lint]] (Planned / blocked on M2b-5)** (`[[adr-0009]]`, `[[adr-0010]]`) — Authenticated `FES2_URL` / `--remote` daemon client mode plus the durable->ephemeral `depends_on` `fes lint` invariant.

Follow-up polish slices (`Ready`): [[m2b-protocol-slot-lint-and-schema-visibility]], [[m2b-decimal-micros-and-verif-verdict-alignment]], and [[m2b-mixed-quantity-scope-and-batched-aggs]]; `proposed`: [[m2b-graph-paths-connective-endpoints-and-schema]].

## Acceptance Criteria

- Multi-clause `quantifiable` queries (`quantifiable.kind=per_diem` + `quantifiable.value>=1000`) correlate strictly per projected row with zero false-positive entry matches or duplicated `QueryOutcome.total` counts.
- `graph.reachable`, `graph.descendants_of(<rel>)=<kb:id>`, and `graph.cycles` handle cyclic FTM networks with `connective` `via` temporal/epistemic joins in bounded time and memory.
- `fes2 artifact ingest --from-proviso -` attaches raw blobs plus OCR/text layers automatically, re-attaching a newer OCR layer marks claims anchored to superseded `layer_hash`es for re-verification, and `fes2 artifact verify` catches missing or tampered blobs.
- A mixed library combining a `markdown_dir` KB, a `sqlite` KB, and a `log_stream` collection supports cross-KB queries, `depends_on` epistemic propagation, and `fes2 --remote ...` access against a shared `fes2 serve` instance with per-KB principal scopes.
