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

- **Derived Schema & Sync (`ADR-0001` §5, `fs_scan.rs`, `sync.rs`, `schema_sql.rs`, `schema_upgrade.rs`, `meta_read.rs`):** Tracks `v3-meta1:<blake3(kb.yaml)>` schema stamps, `PRAGMA user_version` (`301` with `ENABLE_RTREE` / `300` without) zero-lock open fast-path (upgrading legacy/fresh DBs atomically inside `BEGIN IMMEDIATE` with WAL-switch retry and inside-transaction `user_version` re-check via `schema_upgrade.rs`), and per-file `(mtime_ns, size)` rows for `.md` and `.kb/meta/*.jsonl` files. `sync_kb` performs a read-only filesystem stat + `idx_file_stat` snapshot check first and acquires ZERO `BEGIN IMMEDIATE` writer locks when nothing changed on disk, indexes `idx_meta_record` (`query_recent_meta_records`) and parsed `idx_entry.(date_start_s, date_end_excl_s)` bounds (for both string and unquoted numeric YAML `date:` values) alongside covering scalar/list/epistemic indexes, and attaches KB-relative file paths (`<kb>:<rel_path>`) to every sync warning (`KbSyncStats.warnings`). `collect_markdown_files` honors `KbSchema::ignore_globs` (`schema.is_ignored_dir` to prune fully ignored subtrees like `datasets/**` and `schema.is_ignored_path` for file patterns like `**/README*.md`, `**/*.PROVENANCE.md`, and `[a-z]`/`[!0-9]` classes), so adding `ignore_globs` triggers a schema-hash re-sync that purges previously indexed non-entry files.
- **Dynamic Field, Protocol & Graph Tables (`ADR-0002`, `ADR-0007`, `ADR-0008`):** Populates `FTS5`, `idx_field_scalar`, `idx_field_list`, `idx_span`, `idx_edge` (unified directed edges for `ref`, `wikilink`, and `connective`), and `idx_relation_meta` transactionally; auto-drops legacy `idx_link` caches on open (`ensure_edge_schema_upgraded`) and implements `fes2_protocols::LintIndexLookup`.
- **`QueryPlanner`, SQL Pushdown & `SearchBackend` Trait (`ADR-0004`, `query.rs`, `query_sql.rs`, `query_semantic.rs`, `query_hydrate.rs`, `epistemic.rs`):** `SearchBackend::search_lexical` supplies ranked candidate `(entry_rowid, score, fts_expr)` legs (with `e.kb IN (...)` pushed into FTS5 SQL) while `QueryPlanner::execute_query_with_semantic` pushes `kbs`, `--type`, `--tag` (`idx_field_list`), `--since`/`--until` (validating bounds with `ErrorCode::InvalidArgument`, short-circuiting inverted ranges to zero matches, and filtering `idx_entry` date bounds + `idx_temporal` while explicitly excluding `NULL`/empty dates), `--where`, non-geo protocol predicates, and `--epistemic` (via recursive SQL CTE over `idx_edge`) directly into SQL (`SqlFilterPlan`), applying `ORDER BY` strictly before `LIMIT`/`OFFSET` on non-text paged queries and batch-hydrating text candidates in chunked `IN` queries. `query_facets.rs` escapes `%`, `_`, and `\` via `ESCAPE '\'` on `LIKE` queries with deterministic `ORDER BY` before `LIMIT`, `query_protocol_agg.rs` computes quantity rollups in a single bulk SQL query, and `epistemic.rs` exposes `summarize_kb_counts` and `list_entries_with_epistemic_by_types` for pre-aggregated SQL orientation and queue queries. Dispatches `SearchMode::{Lexical, Semantic, Hybrid}`, applies RRF (`1/(60+rank)`) fusion, optional cross-encoder `--rerank` (`rerank_k = (offset + limit).clamp(20, 64)`), facets, pagination, passage-grounded snippet fallbacks, `match_basis` tags (`fts5_bm25`, `semantic_cosine`, `rrf_fusion`, `cross_encoder_rerank`), and calibrated `MatchVerdict` (`tau_cos = 0.38`, `STRONG_COS_THRESHOLD = 0.50`, capping at `Weak` and populating `not_searched` as `"semantic_vectors:<kb> (<n> unembedded)"` when authorized KBs contain unembedded/stale entries; blank/omitted text skips ML embedding/reranking and classifies `Filtered`/`None`).
- **Derived Passage Vector Store & Lazy Embedder/Reranker (`schema_sql.rs`, `vec_chunker.rs`, `semantic_embed.rs`, `vec_store.rs`, M3.6):** Materializes `idx_vec_chunk` (indexed by `idx_vec_chunk_kb_model`) keyed by `(kb, id, content_hash, chunk_idx)` with `model_id`, `dim`, `char_start`, `char_end`, and L2-normalized little-endian `f32` `vec_blob`; implements `chunk_entry_passages` (`800` chars / `160` overlap, exact Unicode scalar offsets), pure-Rust `dot_product_le_bytes` exact cosine scan with `ReadScope` SQLite pre-filtering, incremental `sync_kb_embeddings` (`content_hash` + `model_id` invalidation and stale pruning), `Embedder`/`Reranker` traits with deterministic offline `HashEmbedder`/`HashReranker` (selected via `FES2_EMBEDDER=hash`), and feature-gated (`semantic`) `OnceLock`-backed `FastEmbedEmbedder` (`AllMiniLML6V2Q`) + `FastEmbedReranker` (`Xenova/ms-marco-MiniLM-L-6-v2`) caching weights under `$FES2_MODEL_CACHE_DIR` / `$XDG_CACHE_HOME/fes2/models/` / `~/.cache/fes2/models/` with zero initialization on non-semantic paths.
- **Runtime Leases Table (`ADR-0001` Principle 4, `ADR-0002` §3, `lease.rs`):** Atomic `BEGIN IMMEDIATE` TTL lease acquisition (`claim_lease`), unleased-only acquisition (`claim_lease_if_unleased` returning `ErrorCode::LeaseHeld` if any non-expired lease exists for `pull-next` races), renewal (`heartbeat_lease`), release (`release_lease`), and active/expired classification (`active_lease_for`, `list_active_leases`).
- **Entry File Stat Helpers & `mtime` Sorting (`read_ops.rs`, `schema_sql.rs`, `sync_entry.rs`, `query_sort.rs`):** Exposes `entry_mtime_ns(kb, id)` from `idx_file_stat` (`kind = 'md'`) as the age-ordering fallback for `queue oldest` when frontmatter creation dates are absent. Stores `mtime_ns` directly on `idx_entry` (indexed by `idx_entry_mtime`), upgrades legacy DBs lacking `idx_entry.mtime_ns` via `ensure_entry_mtime_upgraded` (backfilling from `idx_file_stat`), and supports `mtime[:asc|:desc]` / `updated[:asc|:desc]` (`-mtime`, `-updated`) in `parse_sort_spec` and `sort_filtered_candidates` with deterministic tie-breaking (`score` desc, `kb` asc, `id` asc).

## Protocol Tables & ReadScope Readers (`protocol_store.rs`, `protocol_read.rs`)

- **Versioned Schema Stamp:** `sync_kb` records `v3-meta1:<blake3(kb.yaml)>` in `idx_kb_state`, automatically triggering `purge_kb_derived_rows` (including `purge_kb_protocol_rows` and `idx_meta_record`) and full KB re-sync whenever `kb.yaml` or the projection schema version changes.
- **Projected Protocol Tables (`ADR-0007`, `ADR-0008`):** `protocol_store.rs` materializes `idx_temporal`, `idx_location` (paired with virtual R*Tree `idx_location_rtree` when SQLite `ENABLE_RTREE` is compiled in), `idx_quantity`, `idx_identifier`, `idx_alias`, `idx_hub_spoke`, `idx_verification`, and `connective` `idx_edge` rows. Incremental updates and deletes clean up entry rows (`delete_entry_rows` / `delete_entry_protocol_rows`) and paired `idx_location_rtree` rows, maintaining `canonical_index_dump` parity with fresh rebuilds.
- **`ReadScope`-Enforced Readers (`protocol_read.rs`, `read_ops.rs`):** Every protocol and edge reader filters strictly by `ReadScope` before returning results: `query_temporal_overlaps`, `query_locations_within` (antimeridian `±180°` splitting, polar `±89.9°` clamping, and exact `f64` `haversine_km` post-filter), `query_locations_by_address`, `query_quantities`, `query_by_identifier`, `query_by_alias`, `query_hub_spokes` (filtering both hub `kb` and `spoke_kb`), `query_verifications`, and `outgoing_links_in_scope` / `incoming_links_in_scope` / `step_relation_hop_in_scope` (enforcing `src_kb`, `dst_kb`, and `via_kb`). `read_ops.rs` also provides `resolve_link_target_across_scope(source_kb, raw_id, scope)` to resolve bare target IDs across readable sibling KBs for `broken_link` lint classification, `list_entries_fields_by_type(kb, entry_type)` returning `(id, rel_path, fields_json)` rows from `idx_entry` to back `fes2-engine`'s `unique_while_open` write enforcement and `duplicate_dedupe_key` lint checks, plus `find_entries_sharing_field(focal_kb, focal_id, field, raw_value, scope)` querying `idx_field_scalar` and `idx_field_list` within `ReadScope` (excluding `(focal_kb, focal_id)`) to back `source: siblings` orient sections.

## Protocol Query Algebra & Aggregations (`query_protocol*.rs`)

- **Dotted Predicate Compilation & Row Correlation (`query_protocol.rs`, `query_protocol_sql.rs`):** `partition_where_clauses` splits plain frontmatter filters from dotted protocol predicates (`quantifiable`/`financial`, `temporal`, `locatable`, `identifiable`, `alias`, `synthesizing`, `verifiable`) and `graph.*` predicates. `entry_matches_protocol_plan` evaluates each group against a single projected row via `EXISTS` (or `haversine_km` circle intersection for `locatable.within`), supporting `km`/`m`/`mi`/bare radii, multi-`within` intersection, open-ended `temporal.overlaps` intervals (`START..`, `..END`), `value_micros` with `> 9e12` `REAL` fallback, `synthesizing.spoke=kb:id` qualified refs, and `verifiable.*` predicates.
- **Protocol Sorting, Facets & `(unit, kind)` Aggregations (`query_protocol_agg.rs`):** Supports projected `--sort` (`quantifiable.value`, `temporal.start`/`end`, `locatable.distance`/`address`/`country`/`region`), dotted `--group-by` facets (`locatable.*`, `quantifiable.unit`/`kind`, `temporal.precision`, `verifiable.state`/`source_tier`), and `compute_quantity_aggregations` over `summable = 1` rows across the full filtered match set before `limit`/`offset` pagination.

## Graph Traversal & Unified Edge Index (`query_graph.rs`, `query_graph_algo.rs`)

- **Bounded Graph Predicates (`[[adr-0007]]` §3–4):** `build_graph_where_plan` compiles `graph.reachable`, `graph.descendants_of`, `graph.ancestors_of` (honoring `idx_relation_meta.parent` `dst|src` polarity), `graph.downstream_of`, `graph.upstream_of`, and `graph.cycles` (iterative Tarjan SCC detecting cycles `len >= 2` and self-loops) with `=` and `!=` negation, bounded by `graph.max_depth` (default `32`, cap `128`) and `MAX_GRAPH_VISITED = 50_000`, emitting `match_basis: ["graph_traversal"]`.
- **`connective` Via-Entry Filters & Scope:** `load_edges_with_via` excludes `wikilink` rows unless explicitly requested, enforces `ReadScope` on `src_kb`, `dst_kb`, and `via_kb`, and evaluates `graph.via.temporal[.overlaps]` (`=` / `OVERLAPS`) and `graph.via.verifiable.state=` against `idx_temporal` / `idx_verification` for the edge's `(via_kb, via_id)` connective entry. Also exposes `list_relation_edges_in_scope` and `find_relation_cycles` for engine topology linting.

## Index-Only Read Fallback & Scan Error Mapping (`index_fallback.rs`, `fs_scan.rs`)

- **Cached Entry & KB Queries (`index_fallback.rs`):** Exposes `SqliteIndex::has_indexed_kb`, `kb_relations_from_index`, and `get_indexed_entry` (returning `IndexedEntryRecord` populated from `idx_entry`, `idx_fts`, and `idx_span`) to serve `fes2-engine`'s explicit `--from-index` `get` and `orient` fallback when source KB directories are unreadable.
- **Permission & Missing-Root Error Classification (`fs_scan.rs`):** Maps filesystem `PermissionDenied` and `NotFound` errors during KB directory walks to `ErrorCode::PermissionDenied` and `ErrorCode::KbNotFound` so `fes2-engine` can demote unreadable KBs per-KB without aborting readable KBs.
