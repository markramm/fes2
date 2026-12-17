---
id: m3-large-corpus-read-lock-and-sql-query-pushdown
title: "M3.x: Eliminate read-path BEGIN IMMEDIATE locks, push QueryPlanner filters into SQL, and fix large-corpus N+1 loops"
type: backlog_item
summary: "Avoid exclusive SQLite BEGIN IMMEDIATE writer locks on unchanged read syncs, push QueryPlanner filters (--tag, --since/--until, --where, kbs) into SQL, eliminate N+1 loops in orient/queue_pulse/cwd_belongs_to_library, bound daemon concurrency, and prevent silent $PWD library hijacking."
kind: refactor
status: accepted
milestone: M3
priority: high
effort: M
rank: 21
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0007
  - adr-0009
touches:
  - fes2-index
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - performance
  - sqlite
  - daemon
  - p0
---

# M3.x: Eliminate read-path `BEGIN IMMEDIATE` locks, push `QueryPlanner` filters into SQL, and fix large-corpus N+1 loops

## Goal

Eliminate multi-KB / 40k+ entry scaling bottlenecks so read operations never take exclusive SQLite writer locks when nothing changed on disk, filtered queries execute in SQL rather than N+1 Rust loops, and multi-KB workspace resolution remains predictable.

## Scope

- **Zero-lock unchanged reads (`crates/fes2-index/src/sync.rs`):**
  - Perform a read-only filesystem stat / index snapshot check in `SqliteIndex::sync_kb` and only open `TransactionBehavior::Immediate` (`BEGIN IMMEDIATE`) when files were actually added, modified, or removed.
- **SQL pushdown & query correctness in `QueryPlanner` (`fes2-index/src/query.rs`, `query_facets.rs`):**
  - Push `kbs` (`kb IN (...)`), `--tag` (`idx_field_list_field_item`), `--since`/`--until` (`idx_temporal_range`), `--where`, and `--epistemic` filters directly into SQL rather than loading all `idx_entry` rows into Rust and issuing per-row SQLite queries.
  - Escape SQL `LIKE` wildcards (`%`, `_`, `\`) in folder/prefix/tag filters, ensure `--until` explicitly excludes undated (`NULL`/empty) rows, sort before `LIMIT`, and attach the KB-relative file path to every sync/index warning so warnings are actionable on large corpora.
- **Eliminate N+1 loops & bound daemon concurrency (`ops_orient.rs`, `ops_queue.rs`, `daemon.rs`):**
  - Compute unscoped `exec_orient` epistemic summaries via pre-aggregated SQL queries instead of per-entry evaluation loops across tens of thousands of entries.
  - Back `exec_queue_pulse` with indexed `.kb/meta/` summary tables rather than re-reading and parsing every `.kb/meta/*.jsonl` file from disk on every call.
  - Cache/avoid re-parsing every `kb.yaml` in `cwd_belongs_to_library`, and replace unbounded `thread::spawn` per HTTP/Unix connection with bounded worker/SSE limits.
- **Prevent silent `$PWD` library hijacking & anchor relative config paths (`crates/fes2-engine/src/library.rs`):**
  - Ensure configured default/pinned libraries are not silently overridden into a 1-KB `local-<name>` scope simply because `$PWD` or an ancestor directory contains a `kb.yaml`.
  - Resolve relative KB paths inside `.fes2-library.toml` relative to the config file's own directory rather than `$PWD`, so running commands from a subdirectory stays consistent.

## Acceptance Criteria

- Benchmarks/tests on a multi-KB 10k+ entry corpus show unchanged read queries acquire zero `BEGIN IMMEDIATE` transactions and `QueryPlanner` executes `--tag`/`--since`/`--where` filters in single-digit SQL queries (no per-row N+1 loops).
- Unscoped `orient` and `queue pulse` execute in `<100ms` on a 10k+ entry fixture without re-parsing all `.kb/meta/*.jsonl` files from disk.
- Running `fes` inside a single-KB subdirectory honors explicit `FES2_LIBRARY` / configured precedence rules predictably without silent subset scoping.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
