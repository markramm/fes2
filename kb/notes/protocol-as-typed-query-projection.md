---
id: protocol-as-typed-query-projection
title: Protocols as Typed Query-Engine Table Projections
type: note
summary: "Exploration note: modeling each Protocol as a standardized datatype projected into a fixed-schema index table row with engine-backed query semantics (GIS, FTS, numeric ranges, temporal intervals, graph edges)."
tags:
  - protocols
  - query-engine
  - architecture
  - idea
---

# Protocols as Typed Query-Engine Table Projections

## Core Concept

Treat each Protocol as a standardized datatype whose slot mapping projects fields from arbitrary Markdown entry types into a fixed-schema row (or set of rows, for multi-instance slots such as financial figures or hyperedges) in a dedicated derived index table (`idx_<protocol>`), paired with fixed query semantics executed by the query engine.

Viewed this way, the set of first-class Protocols corresponds directly to what the index and query engine can natively store, index, and query:

- **GIS / spatial search (`locatable`)**: fixed coordinate/jurisdiction columns backed by bounding-box/R-Tree spatial predicates and hierarchical state/FIPS rollups (`idx_location`).
- **Full-text search (base / corpus FTS)**: standardized text columns backed by FTS5 / BM25 tokenization and snippets.
- **Numeric ranges & typed aggregations (`financial`, `temporal`)**: fixed normalized numeric/unit or bound columns backed by range scans, overlap checks, and unit-safe rollups (`idx_financial`, `idx_temporal`).
- **Graph & hyperedge traversal (`connective`, `synthesizing`)**: fixed endpoint/role edge rows backed by indexed 1-to-N hop graph traversals and staleness joins (`idx_edge`, `idx_hub_spoke`).
- **External identifier resolution (`identifiable`)**: normalized `(scheme, normalized_id)` rows backed by exact-match / alias lookups (`idx_identifier`, `idx_alias`).
- **Epistemic & runtime coordination state (`verifiable`, `claimable`)**: fixed status/lease rows combining entry slots with `.kb/meta/` records or runtime WAL leases (`idx_verification`, `idx_lease`).

## Why This Framing Is Useful

- **Clarifies what is vs. is not a Protocol:** Protocols map to standardized derived index datatypes and query-engine capabilities, rather than arbitrary per-type imperative hooks or UI templates.
- **Keeps cross-KB and cross-type queries uniform:** Any entry type in any KB that binds a Protocol projects into the exact same canonical table schema, so one predicate or aggregation works everywhere without domain-specific code.
- **Sharpens the crate boundary:** `[[fes2-protocols]]` remains pure slot validation plus deterministic `Entry -> canonical typed rows` projection and predicate/lint specifications, while `[[fes2-index]]` owns physical storage, SQLite R-Tree / B-Tree / FTS5 indexes, and swappable backends under `[[adr-0004]]`.

## Open Questions to Explore Before `[[m2-core-protocols-queues-and-daemon]]`

1. Should `Protocol` expose a declarative typed-row schema (`ColumnSpec` plus index hints such as `btree`, `rtree`, `fts`, or `vector`) so `[[fes2-protocols]]` stays completely free of SQL and storage code while `[[fes2-index]]` materializes the tables and indexes?
2. Which engine capabilities should be first-class column/index primitives (for example, SQLite `R*Tree` for `locatable` bbox/radius GIS, integer/real range indexes for `financial` and `temporal`, normalized token/identifier indexes for `identifiable`)?
3. Can simpler user-defined protocols eventually be composed declaratively in `kb.yaml` out of these engine table primitives, reserving compiled Rust for genuinely new index structures or transactional runtime state (such as `claimable` WAL leases)?

## Related Entries

- [[adr-0002]] — Declarative `kb.yaml` v2 schemas and the Protocol architecture
- [[adr-0004]] — `SearchBackend` seam and search architecture
- [[fes2-protocols]] — Compiled Rust `Protocol` trait and first-party protocols
- [[fes2-index]] — SQLite WAL derived index and `SearchBackend` implementations
- [[m2-core-protocols-queues-and-daemon]] — Milestone 2 scope covering compiled protocols and queues
