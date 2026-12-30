---
id: adr-0007
title: "Protocol table projections, unified graph topologies, and query algebra"
type: adr
summary: "Amends ADR-0002: models Protocols as fixed-schema engine table projections with a dotted query algebra, generalizes financial->quantifiable and unified locatable (hierarchy + address + R*Tree), and unifies tree/DAG/FTM networks over idx_edge."
adr_number: "0007"
amends:
  - adr-0002
date: "2026-12-16"
deciders:
  - mark
related_adrs:
  - adr-0001
  - adr-0003
  - adr-0004
  - adr-0008
status: accepted
tags:
  - protocols
  - query-engine
  - graph
  - ftm
  - schema
  - architecture
---

# ADR-0007: Protocol table projections, unified graph topologies, and query algebra

## Context

Moving from Pyrite v1's imperative Python plugins to a small default set of compiled Rust Protocols requires standardizing both ends of the bridge: flexible domain field spelling and schema enforcement in `kb.yaml`, and canonical fixed-schema query-engine tables plus composable query semantics in `[[fes2-index]]`.

In real investigative workflows (FollowTheMoney / FTM networks, corporate subsidiary trees, task/premise DAGs, and multi-granularity spatial records mixing counties with exact street addresses), these domain views need to compose cleanly with full-text search without multiplying ad-hoc per-type tables or building parallel query engines.

## Decision

### 1. Protocols as standardized `(Slot Map -> Canonical Table -> Query Operators)` projections

- **Crate-DAG direction (`[[adr-0006]]` §1):** `[[fes2-protocols]]` depends only on `[fes2-model, fes2-patch]` (and accepts a narrow read-only `LintIndexLookup` trait for gate checks), while `[[fes2-index]]` depends on `[[fes2-protocols]]`.
- Each Protocol in `[[fes2-protocols]]` declares:
  1. A pure `TableSpec` (fixed columns plus index hints such as `BTree`, `RTree`, `Unique`).
  2. A pure deterministic projection `Entry + Meta -> Vec<ProtocolRow>` producing 0, 1, or N rows keyed by `(kb, id)`.
  3. Typed predicate, sort, and aggregation descriptors plus protocol-specific `lint` rules.
- `[[fes2-index]]` owns all physical DDL, SQLite tables/indexes, and query execution—separating SQLite relational/protocol/graph planning (`QueryPlanner`) from narrow ranked retrieval legs (`SearchBackend::search_lexical` in `[[adr-0004]]` §1) so future backends (`Tantivy`, vectors, rerankers) compose without duplicating relational joins.
- Because every protocol row keys on `(kb, id)`, every protocol predicate composes automatically with `idx_fts` full-text search, dynamic `idx_field_*` filters, and every other protocol inside one unified query plan.

### 2. Refinements to the 8 first-party Protocols (amending `[[adr-0002]]` §5)

- **Unified `locatable` (`idx_location` + `idx_location_rtree`)**: One protocol covers both geographic areas/jurisdictions and fixed GIS street addresses. Fixed schema:
  `(loc_rowid INTEGER PRIMARY KEY, kb, id, slot, precision ['point'|'address'|'area'|'jurisdiction'], country, region, subregion, code, normalized_address, lat, lon, min_lat, max_lat, min_lon, max_lon)`.
  - SQLite `USING rtree(loc_rowid, min_lat, max_lat, min_lon, max_lon)` joins via surrogate `i64` `loc_rowid` (`ENABLE_RTREE` verified at startup; `NULL`-coord jurisdiction-only rows are omitted from `idx_location_rtree`).
  - `idx_location` keeps `f64` `lat`/`lon` as source of truth (since SQLite `R*Tree` quantizes bounds to `f32`); `locatable.within` scales longitude deltas by $1/\cos(\text{lat})$, splits across the `±180°` antimeridian, and applies an exact `f64` Haversine post-filter returning `DISTINCT (kb, id)`.
  - `normalized_address` enables FTM shared-address deduplication (`--group-by locatable.address`); per-type granularity requirements live in `kb.yaml` field/slot validation rather than splitting `addressable` from `locatable`.
- **Generalized `quantifiable` (replaces `financial`, with `financial` accepted as a schema alias/preset)**: Projects `(kb, id, slot, value, value_micros, unit, kind, summable, as_of, period, denominator)` into `idx_quantity`.
  - Captures optional `as_of`, `period`/`window`, and `denominator` metadata so numeric type, scope, and date cannot detach from digits during extraction (`[[adr-0008]]`).
  - Currency values accumulate in fixed-scale integer/decimal micro-units in Rust (avoiding SQLite `SUM(REAL)` IEEE-754 drift), normalize `unit` tokens at write/lint time, and distinguish extensive `summable: true` quantities (`ceiling`, `obligated`, `beds`) from intensive rates (`per_diem`) or overlapping multi-period totals (`sum`, `avg`, `min`, `max` require matching `(unit, kind)` and `summable: true`).
- **Temporal interval bounds (`temporal` -> `idx_temporal`)**: Normalizes `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, and timestamps into half-open integer epoch intervals `[start_s, end_excl_s)` paired with a `precision` (`year|month|day|timestamp`) column; ongoing/open-ended intervals encode `end_excl_s = i64::MAX` (`end_open = 1`) rather than `NULL` so overlap queries (`a_start < b_end AND b_start < a_end`) include active agreements cleanly.
- **Unifying `verifiable` with M1 `EpistemicState` (`[[adr-0008]]`)**: `verifiable` projects and indexes the canonical `EpistemicState` lattice defined in `[[adr-0008]]` (zero separate parallel state engine); remaining protocols (`identifiable`, `connective`, `claimable`, `synthesizing`) preserve their `[[adr-0002]]` §5 scope.

### 3. Unified directed graph model (`idx_edge`) & relation topologies (`tree` | `dag` | `network` | `symmetric`)

- **Consolidates M1 `idx_link` into `idx_edge`:** Rather than maintaining parallel link and edge tables, one canonical table stores all graph edges:
  `idx_edge(src_kb, src_id, relation, dst_kb, dst_id, via_kb, via_id, src_role, dst_role, weight, epistemic_role, source_kind)` where `source_kind` distinguishes typed `ref` fields, `connective` FTM hyperedges (`via_kb, via_id` non-null), and untyped Markdown `wikilink`s (so untyped `[[wikilink]]`s never trigger `tree`/`dag` cycle lint errors).
- **Relation topology declaration & polarity:** Every relation in `kb.yaml` `relations:` may declare `topology: tree | dag | network | symmetric` (default: `network` for directed relations, `symmetric` when `inverse == name`). For `topology: tree`, schemas must specify `parent: dst | src` (`subtask_of` has `parent: dst` so `out-degree <= 1`; `subsidiaries` has `parent: src` so `in-degree <= 1`).
- **`via_kb, via_id` joins & bounded traversal rules:** Recursive traversals cross direct `ref`s and reified FTM `connective` entries (`Ownership`, `Directorship`, `Payment`, `Contract`, `Sanction`) in one model, joining `via` against `idx_temporal` and `idx_verification`.
  - **SQLite `WITH RECURSIVE` guardrail:** Path-carrying `WITH RECURSIVE` CTEs (e.g., string-concatenated `path` cycle checks that defeat `UNION` deduplication and explode to $O(d^k)$ on cyclic FTM hubs) are **forbidden**. Reachability operators (`graph.ancestors_of`, `graph.descendants_of`, `graph.upstream_of`, `graph.downstream_of`, `graph.reachable`) must use pure 2-column `UNION` CTEs (`(kb, id)`) or bounded Rust BFS (`HashSet` visited set); `graph.paths` and `graph.cycles` must execute in Rust (Tarjan SCC / bounded elementary paths) with explicit depth and result caps.

### 4. Standardized dotted Query Algebra & Phasing (`[[adr-0003]]`, `[[adr-0004]]`)

- **Typed AST & multi-row correlation:** Every surface shares a structured `QueryRequest` AST with explicit `WhereClause { target, op, value }` (`=`, `!=`, `<`, `<=`, `>`, `>=`, `within`, `overlaps`, `in`), eliminating naive `=` parsing bugs (`quantifiable.value>=1000000` is never split into key `quantifiable.value>`).
  - Multi-clause filters against the same multi-row protocol (e.g., `quantifiable.kind=per_diem` AND `quantifiable.value>=100`) correlate within the **same projected row** (`EXISTS` over one tuple alias or row-grouped subquery) and project `DISTINCT (kb, id)` into the entry hit set so multi-row entries never corrupt `QueryOutcome.total`.
  - `QueryOutcome` gains a dedicated typed `aggregations` map partitioned by `(unit, kind)` alongside `facets`.
- **Non-colliding `graph.*` syntax:** Colon `:` remains reserved strictly for `<kb>:<id>` references (`[[adr-0002]]`); graph predicates take relation arguments explicitly, e.g. `--where "graph.descendants_of(parent_org)=corp:holding-co"`.
- **Milestone phasing:** `[[m2a-coordination-leases-orient-commit-mcp]]` delivers `claimable` WAL coordination, role `orient`, `commit`, core MCP, and `[[adr-0008]]` epistemic enforcement; `[[m2b-protocols-query-algebra-and-rest-sse]]` delivers the remaining compiled protocol table projections (`R*Tree` GIS, `quantifiable` rollups, `idx_edge` graph queries, `synthesizing`), `WhereClause` AST extensions, `aggregations`, and `QueryPlanner` wiring—gated by concrete queries from `fes2 migrate --dry-run`.

## Consequences

- **Positive:** Full composability across FTS5, GIS/spatial, temporal intervals, unit/denominator-safe numeric ranges, epistemic status, and FTM multi-hop graphs; cycle-free `fes2-index -> fes2-protocols` crate layering; bounded graph traversals; zero plugin sprawl.
- **Tradeoffs & Guardrails:**
  - Startup check verifies `sqlite_compileoption_used('ENABLE_RTREE')` when `locatable` spatial queries run; `idx_location_rtree` row cleanup stays paired with `idx_location` inside `delete_entry_rows` and `purge_kb_derived_rows`.
  - All `network` recursive/path queries enforce explicit max-depth and result caps.

## Implementation Status

- **Shipped (`[[m2b-1-protocol-table-projections]]`, `[[m2b-2-dotted-query-algebra-and-aggregations]]`, `[[m2b-3-unified-idx-edge-topologies-and-graph-queries]]`):** All derived protocol tables (`idx_temporal`, `idx_location` + `idx_location_rtree` with startup `ENABLE_RTREE` check and antimeridian/Haversine `locatable.within`, `idx_quantity` aliasing `financial`, `idx_identifier`, `idx_alias`, `idx_hub_spoke`, `idx_verification`), consolidated `idx_edge` + `idx_relation_meta` (`tree`/`dag`/`network`/`symmetric` topology `lint`), structured `WhereClause` dotted query algebra with same-row correlation, `(unit, kind)`-partitioned summable `aggregations`, and bounded BFS / Tarjan SCC `graph.*` predicates with `ReadScope` enforcement.
- **Shipped since:** protocol slot lint and schema visibility (`[[m2b-protocol-slot-lint-and-schema-visibility]]`); a BFS walk that leaves entries out at its 50,000-entry visit cap sets `graph_truncated` on the result (`[[graph-walk-reports-when-it-hits-the-visit-cap]]`).
- **Deferred:** Fixed-scale decimal parsing for `value_micros` & verification verdict alignment (`[[m2b-decimal-micros-and-verif-verdict-alignment]]`), mixed quantity scope (`[[m2b-mixed-quantity-scope-and-batched-aggs]]`), and `graph.paths` / connective endpoint extensions (`[[m2b-graph-paths-connective-endpoints-and-schema]]`).

## References

- [[adr-0002]] — Declarative `kb.yaml` v2 schemas and extensible Protocols
- [[adr-0003]] — Headless surfaces, verb algebra, and contracts
- [[adr-0004]] — `SearchBackend` seam and search architecture
- [[adr-0006]] — Boring Rust anti-sprawl guardrails and Small/Medium/Large test architecture
- [[adr-0008]] — Truth-functional epistemic engine, source tiers, and artifact bridge
- [[protocol-as-typed-query-projection]] — Exploration note behind this ADR
- [[fes2-protocols]] — Protocol binding checks, projection functions, and `LintIndexLookup`
- [[fes2-index]] — SQLite WAL derived index, `QueryPlanner`, and `SearchBackend`
- [[m2a-coordination-leases-orient-commit-mcp]] — M2a coordination core
- [[m2b-protocols-query-algebra-and-rest-sse]] — M2b extended protocols, query algebra, and REST+SSE
