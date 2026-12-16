---
id: fes2-index
title: "fes2-index: SQLite WAL derived index, FTS5/facets, QueryPlanner, SearchBackend, and lease store"
type: component
summary: "Manages the disposable SQLite WAL search/facet/protocol/graph cache, stat-delta sync, QueryPlanner vs. SearchBackend seam, and ephemeral worker TTL leases."
kind: crate
repo_path: "crates/fes2-index"
owner: core
implements:
  - adr-0001
  - adr-0002
  - adr-0004
  - adr-0006
  - adr-0007
  - adr-0008
depends_on:
  - fes2-model
  - fes2-patch
  - fes2-protocols
tags:
  - crate
  - sqlite
  - search
  - leases
---

# `fes2-index`

SQLite WAL storage, derived protocol table materialization, and indexing crate (`depends_on: [fes2-model, fes2-patch, fes2-protocols]`).

## Public Seam (`src/lib.rs`)

- **Derived Schema & Sync (`ADR-0001` §5):** Tracks `blake3(kb.yaml)` schema stamps and per-file `(mtime_ns, size)` rows for `.md` and `.kb/meta/*.jsonl` files, recording corrupt/duplicate diagnostics for `fes2 lint`.
- **Dynamic Field, Protocol & Graph Tables (`ADR-0002`, `ADR-0007`, `ADR-0008`):** Populates `FTS5`, `idx_field_scalar`, `idx_field_list`, `idx_span`, and `idx_link` (`idx_edge` in M2b) transactionally; implements `fes2_protocols::LintIndexLookup`.
- **`QueryPlanner` & `SearchBackend` Trait (`ADR-0004`):** `SearchBackend::search_lexical` supplies ranked candidate `(entry_rowid, score, fts_expr)` legs while `QueryPlanner` applies structural/epistemic filters, facets, pagination, and `MatchVerdict`.
- **Runtime Leases Table (`ADR-0001` Principle 4, `ADR-0002` §3):** Atomic `BEGIN IMMEDIATE` TTL lease acquisition, renewal (`heartbeat`), release, and active/expired classification.

## Protocol Tables & ReadScope Readers (`protocol_store.rs`, `protocol_read.rs`)

- **Versioned Schema Stamp:** `sync_kb` records `v2-proto1:<blake3(kb.yaml)>` in `idx_kb_state`, automatically triggering `purge_kb_derived_rows` (including `purge_kb_protocol_rows`) and full KB re-sync whenever `kb.yaml` or the projection schema version changes.
- **Projected Protocol Tables (`ADR-0007`, `ADR-0008`):** `protocol_store.rs` materializes `idx_temporal`, `idx_location` (paired with virtual R*Tree `idx_location_rtree` when SQLite `ENABLE_RTREE` is compiled in), `idx_quantity`, `idx_identifier`, `idx_alias`, `idx_hub_spoke`, and `idx_verification`. Incremental updates and deletes clean up both entry rows (`delete_entry_protocol_rows`) and paired `idx_location_rtree` rows, maintaining `canonical_index_dump` parity with fresh rebuilds.
- **`ReadScope`-Enforced Readers (`protocol_read.rs`):** Every protocol query filters strictly by `ReadScope` before returning results: `query_temporal_overlaps`, `query_locations_within` (antimeridian `±180°` splitting, polar `±89.9°` clamping, and exact `f64` `haversine_km` post-filter), `query_locations_by_address`, `query_quantities`, `query_by_identifier`, `query_by_alias`, `query_hub_spokes` (filtering both hub `kb` and `spoke_kb`), and `query_verifications`.

## Protocol Query Algebra & Aggregations (`query_protocol*.rs`)

- **Dotted Predicate Compilation & Row Correlation (`query_protocol.rs`, `query_protocol_sql.rs`):** `partition_where_clauses` splits plain frontmatter filters from dotted protocol predicates (`quantifiable`/`financial`, `temporal`, `locatable`, `identifiable`, `alias`, `synthesizing`, `verifiable`) grouped by `(ProtoTable, slot)`. `entry_matches_protocol_plan` evaluates each group against a single projected row via `EXISTS` (or `haversine_km` circle intersection for `locatable.within`), supporting `km`/`m`/`mi`/bare radii, multi-`within` intersection, open-ended `temporal.overlaps` intervals (`START..`, `..END`), `value_micros` with `> 9e12` `REAL` fallback, `synthesizing.spoke=kb:id` qualified refs, and `verifiable.*` predicates.
- **Protocol Sorting, Facets & `(unit, kind)` Aggregations (`query_protocol_agg.rs`):** Supports projected `--sort` (`quantifiable.value`, `temporal.start`/`end`, `locatable.distance`/`address`/`country`/`region`), dotted `--group-by` facets (`locatable.*`, `quantifiable.unit`/`kind`, `temporal.precision`, `verifiable.state`/`source_tier`), and `compute_quantity_aggregations` over `summable = 1` rows across the full filtered match set before `limit`/`offset` pagination.
