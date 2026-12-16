---
id: m2b-protocols-query-algebra-and-rest-sse
title: "M2b: Protocol projections, graph topologies, CollectionStore backends, layered artifacts, and remote daemon"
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
  - adr-0009
  - adr-0010
---

# M2b: Protocol projections, graph topologies, `CollectionStore` backends, layered artifacts, and remote daemon

## Goal

Deliver generalized protocol table projections, unified `idx_edge` graph traversals, dotted `WhereClause` query algebra, layered non-Markdown artifacts and log sources (with Proviso auto-ingest), pluggable per-KB `CollectionStore` backends beyond `.md`-in-Git, and shared-server `FES2_URL` remote client mode.

## Scope

1. **Compiled Protocol Table Projections (`[[adr-0007]]`, `[[fes2-protocols]]`, `[[fes2-index]]`)**
   - `temporal` (`idx_temporal` half-open `[start_s, end_excl_s)` bounds + `i64::MAX` open-end + `precision`), `locatable` (`idx_location` + `idx_location_rtree` with Haversine post-filter & `normalized_address`), `quantifiable` (`idx_quantity` fixed-scale currency + `summable` extensive vs. rate separation + `as_of`/`period`/`denominator`, aliasing `financial`), `identifiable` (`idx_identifier` + `idx_alias`), `synthesizing` (`idx_hub_spoke`), and `verifiable` (`idx_verification` aligned to `[[adr-0008]]`).
2. **Unified `idx_edge` & Relation Topologies (`[[adr-0007]]` §3)**
   - Consolidate `idx_link` into `idx_edge` (`via_kb, via_id`, `epistemic_role`, `source_kind`), enforce `tree` (`parent: dst | src`) / `dag` / `network` invariants in `lint`, and implement bounded 2-column `UNION` / Rust BFS `graph.*` traversal + Tarjan SCC cycle detection.
3. **Standardized Dotted Query Algebra (`[[adr-0007]]` §4)**
   - Upgrade `QueryRequest` to structured `WhereClause { target, op, value }`, same-row tuple correlation for multi-clause protocols, `--sort`, and `QueryOutcome.aggregations` partitioned by `(unit, kind)`.
4. **Layered Artifacts, Log Sources & Proviso Ingest (`[[adr-0008]]` §4, `[[adr-0009]]` §3)**
   - Configured external read-only archive roots (e.g., `$PROVISO_ARCHIVE`) + gitignored `.kb/artifacts/`, `fes2 artifact attach`, `fes2 artifact attach-layer` (OCR text, transcripts, extracted tables keyed by `(source_hash, layer_hash)` with `verbatim_text_layer`), `fes2 artifact ingest --from-proviso -` auto-creating raw + derived layers from Proviso manifests, and `fes2 artifact verify` integrated into `fes2 lint`.
   - First-class line/row slice locators (`line:1420`, `lines:1420-1435`) for log sources and optional `source_artifact` FTS5 search hits.
5. **Per-KB `CollectionStore` Backends & Shared-Server Remote Mode (`[[adr-0009]]` §1–§2)**
   - Extract the `CollectionStore` trait and ship concrete `sqlite` / `log_stream` backends alongside `markdown_dir`, all indexing into the shared FTS5, protocol, and epistemic engine.
   - Add remote client mode (`FES2_URL` / `--remote`) over TLS/Tailscale with authenticated per-KB `Principal` read/write scopes.
6. **Zero-Cost Authz & Retention Seams (`[[adr-0010]]`)**
   - Require explicit `ReadScope` on every `SqliteIndex` / `QueryPlanner` / `idx_location_rtree` / `idx_edge` query, route engine handle resolution through a default `AllowAll` `Authorizer` trait, tag `SseEvent` with `kb`, and add the durable->ephemeral `depends_on` `lint` invariant.

## Acceptance Criteria

- Multi-clause `quantifiable` queries (`quantifiable.kind=per_diem` + `quantifiable.value>=1000`) correlate strictly per projected row with zero false-positive entry matches or duplicated `QueryOutcome.total` counts.
- `graph.reachable`, `graph.descendants_of(<rel>)=<kb:id>`, and `graph.cycles` handle cyclic FTM networks with `connective` `via` temporal/epistemic joins in bounded time and memory.
- `fes2 artifact ingest --from-proviso -` attaches raw blobs plus OCR/text layers automatically, re-attaching a newer OCR layer marks claims anchored to superseded `layer_hash`es for re-verification, and `fes2 artifact verify` catches missing or tampered blobs.
- A mixed library combining a `markdown_dir` KB, a `sqlite` KB, and a `log_stream` collection supports cross-KB queries, `depends_on` epistemic propagation, and `fes2 --remote ...` access against a shared `fes2 serve` instance with per-KB principal scopes.
