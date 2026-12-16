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
