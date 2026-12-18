---
id: m4-index-scaling-fast-paging-meta-stat-and-targeted-artifact-sync
title: "M4: Fix 10k-entry scaling cliffs (SQL fast paging, meta canonicalize storm, targeted artifact sync, vector pre-filter, OnceLock retry)"
type: backlog_item
summary: "Remove the global idx_quantity fast-paging kill switch, eliminate per-file canonicalize() syscalls in collect_meta_files, narrow artifact manifest invalidation to affected verification hashes, replace full-queue blocker scans with direct lookups, pre-filter vector scans, and prevent permanent OnceLock error poisoning."
effort: M
kind: refactor
milestone: M4
priority: medium
rank: 7
status: proposed
subtask_of: m4-api-ui-readiness-and-public-launch
touches:
  - fes2-index
  - fes2-engine
tracks:
  - adr-0001
  - adr-0007
tags:
  - m4
  - performance
  - index
  - scaling
  - wave-d
---

# M4: Fix 10k-entry scaling cliffs (SQL fast paging, meta stat storm, targeted artifact sync, vector pre-filter, `OnceLock` retry)

## Goal

Eliminate five concrete O(N) / N+1 latency and memory cliffs identified at 10k–50k entries:

1. **Remove global SQL `LIMIT/OFFSET` fast-paging kill switch (`crates/fes2-index/src/query.rs:294`):** Stop aborting `try_execute_fast_paged_query` whenever `has_summable_quantities_in_kbs` is true. Keep SQL `LIMIT/OFFSET` active unconditionally and compute `QuantityAggregation` via a dedicated SQL `SUM/MIN/MAX ... GROUP BY unit, kind` query over `SqlFilterPlan`.
2. **Eliminate per-file `canonicalize()` storm & double meta reads (`fs_scan.rs:213`, `sync.rs:435`):** Once `.kb/` and `.kb/meta/` are verified symlink-free via `symlink_metadata`, avoid calling `std::fs::canonicalize()` on every `.kb/meta/*.jsonl` file during `is_ro_snapshot_unchanged`, and avoid reading/parsing dirty meta files twice during `sync_kb`.
3. **Target artifact manifest invalidation (`sync.rs:315-325`, `ops_artifact.rs:338-386`):** Narrow `sync_artifact_manifest_stat` and `compute_staleness_delta` to `SELECT DISTINCT id FROM idx_verification WHERE kb = ?1 AND layer_hash IN (...)` (or matching source hashes) instead of re-indexing every entry that has any meta record.
4. **Eliminate full-queue blocker scans & per-hit epistemic N+1 (`ops_queue_gates.rs:448`, `query_hydrate.rs:91-95`):** Replace `collect_unresolved_blockers`'s full-library `collect_queue(scoped, index, None)` call with direct blocker-ID lookups, and batch epistemic summary resolution for a query page.
5. **Pre-filter semantic vector scans & stop permanent `OnceLock` error poisoning (`vec_store.rs:365-453`, `semantic_embed.rs:38-40`):** Apply `SqlFilterPlan` candidate rowids before loading `vec_blob` chunks into Rust, and replace `OnceLock<Result<Mutex<...>, String>>` with retryable lazy init so one transient model load failure does not permanently brick `fes2 serve`.

## Acceptance Criteria

- Non-text `fes query --limit 10` uses SQL `LIMIT/OFFSET` fast paging even when the KB contains `summable = 1` quantity rows, while `QuantityAggregation` totals remain identical to full-scan parity tests.
- Appending a new artifact layer marks only entries referencing the affected source/layer hashes dirty (verified by test).
- `collect_meta_files` avoids per-file `realpath()` syscalls while keeping `O_NOFOLLOW` / escaping-symlink security tests 100% green.
- Transient embedder init errors recover on subsequent calls instead of permanently poisoning the daemon process.
- Covered by parity, scaling, and security regression tests in `fes2-index` and `fes2-engine`.
