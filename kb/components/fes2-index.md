---
id: fes2-index
title: "fes2-index: the SQLite index built from a KB's files"
type: component
summary: "Keeps a SQLite index of a KB's entries, meta records and links, rebuilt from the files, and answers searches, filters and graph queries from it."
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

`fes2-index` keeps a SQLite database that mirrors a KB's Markdown entries, its `.kb/meta/` ledgers and its artifact manifest, and answers every search, filter and graph question from that database. The index is a cache: sync rebuilds any part of it from the files. The crate depends on `fes2-model`, `fes2-patch` and `fes2-protocols`.

## What it promises

- The files are the truth. Nothing in the index is written back to them, and a change to `kb.yaml` purges the KB's rows and re-indexes it.
- Sync compares each file's size and modification time with what it stored. When nothing changed, it takes no write lock.
- A file indexed just after it was written also gets a content hash, so a same-size edit inside one clock tick is still seen (`sync/racy.rs`).
- Otherwise an edit that keeps both the size and the exact modification time is missed until the file's time changes or the index is rebuilt. [Which edits sync sees](../../docs/architecture.md#which-edits-sync-sees) states the whole promise.
- Queries, graph walks, protocol readers and epistemic state all take a `ReadScope`, the set of KBs the caller may read, and return nothing from outside it.
- Epistemic state has two implementations, one in Rust and one in SQL, and they must agree (`epistemic/`). See [[adr-0008]].
- Leases are kept in a separate database, `leases.db`, keyed by KB root and entry id. An expired lease counts as absent.
- A database written by a newer version of FeS2 is refused with an error; one written by an older version is upgraded in place.
- A damaged index database is moved aside, never deleted, and a new one is built from the files. SQLite's integrity check decides, so a busy database, pages that cannot be read for now, or a damaged `leases.db` do not move it (`recover.rs`; the engine's `library/recover.rs` runs it and warns).
- A read that fails is an error, never a shorter answer, because the rebuild starts from an error. Where one is dropped, a comment says why.
- Symlinks are skipped when sync walks a KB.

## Layout

All paths are under `crates/fes2-index/src/`.

- `lib.rs`: the public exports, and a one-line map of the modules.
- `schema/`: the `SqliteIndex` handle, the `CREATE TABLE` statements, and upgrades from older versions.
- `sync/`: reads files into the index: entries, links, meta records and the artifact manifest.
- `fs_scan.rs`: finds the files sync should read, and prints the index as text for tests.
- `query/`: the query planner, with its filters, sorting, facets, protocol and graph predicates, semantic search, and the report of what a query did not cover.
- `fts_backend.rs`: full-text search over SQLite FTS5.
- `epistemic/`: each entry's state (verified, stale, contested or unknown) from its meta records.
- `protocol/`: writes and reads the typed tables for times, locations, quantities, identifiers, aliases, hubs and verifications. See [[adr-0007]].
- `vector/`: passage chunking, embedding and cosine search. The model-backed embedder needs the `semantic` Cargo feature, which is on by default.
- `neighbors.rs`: breadth-first walk of the links around one entry.
- `read_ops.rs`, `meta_read.rs`, `index_fallback.rs`, `complete.rs`: point reads, meta record reads, whole entries served from the index alone, and tab-completion lookups.
- `sql_read.rs`: helpers that run a query and pass on every row error.
- `read_pool.rs`: a bounded pool of read-only connections.
- `recover.rs`: checks an index for damage, moves a damaged one aside, and notices when the open file was replaced.
- `lease.rs`, `durable_claim_store.rs`: queue leases, and the claim state derived from meta records.
- `record_name.rs`, `cache_inspect.rs`: exact-case checks on meta file names, and reading which KB a database file belongs to.

## Where to start reading

1. `crates/fes2-index/src/lib.rs` for the module map.
2. `crates/fes2-index/src/schema/ddl.rs` for the tables. Everything else reads or writes them.
3. `crates/fes2-index/src/sync/mod.rs`, at `sync_kb`, then `sync/entry.rs` to see one file become rows.
4. `crates/fes2-index/src/query/planner.rs`, at `QueryPlanner::execute`, for how a query runs from text search to paged hits. See [[adr-0004]].
