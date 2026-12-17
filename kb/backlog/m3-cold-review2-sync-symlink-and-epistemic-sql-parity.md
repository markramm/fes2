---
id: m3-cold-review2-sync-symlink-and-epistemic-sql-parity
title: "Cold Review #2 (Index): incremental sync ID swap/dup fix, known_library_kbs invalidation, fs_scan symlink safety, and epistemic SQL parity"
type: backlog_item
effort: M
kind: bug
milestone: M3
priority: high
rank: 16
status: accepted
---

# Cold Review #2 — Index Sync, Symlink Safety & Epistemic SQL Parity

Addresses Cold Review #2 High findings (B-H1, B-H2, B-H3, A-H4) and Low polish (B-L9, B-L10, B-L11) in `fes2-index` + `ops_lint.rs`:

1. **Incremental sync ID swap & duplicate-ID cleanup (`sync.rs`, `sync_entry.rs`):** Collect old `st.entry_id` values from all modified/deleted `.md` files into `dirty_entry_ids` before indexing; delete changed entries in pass 1 and re-index all modified + affected surviving files in pass 2 so ID swaps (`a: x->y`, `b: y->z`) and duplicate-ID fixes never wipe surviving rows.
2. **`known_library_kbs` cache invalidation & stale KB pruning (`sync.rs`):** Incorporate sorted `known_library_kbs` hash into `schema_hash` (so adding/removing sibling KBs invalidates cached verification self-citation checks) and avoid using stale `idx_kb_state` rows when `known_library_kbs` is explicitly populated.
3. **`fs_scan::walk_dir_md` symlink safety (`fs_scan.rs`):** Use `symlink_metadata`, safely skip dangling/cyclic/escaping symlinks (or reject outside-root escapes cleanly without aborting sync or stack-overflowing on ancestor symlink loops), matching `collect_meta_files`.
4. **Rust vs. SQL epistemic parity & `TRIM()` (`epistemic_sql.rs`, `epistemic.rs`, `sync_entry.rs`, `ops_lint.rs`):**
   - Align `epistemic_sql.rs` with `epistemic.rs` on diamond/cycle-to-root `ReadScope` graphs (do not allow `res_comp` to leak out-of-scope contradictions on the root or visibly-reached nodes).
   - Trim `direct_status` consistently (`TRIM(...)` in `epistemic_sql.rs`, `.trim()` on `direct_status` in `sync_entry.rs` and `ops_lint.rs`).
5. **Low index polish (`schema_sql.rs`, `query_sql.rs`):** Invalidate/backfill `idx_location_rtree` when upgrading `user_version = 300 -> 301`; treat empty-string `date: ""` scalars like `NULL` in `DateAsc` sorting.

## Acceptance Criteria
- Swapping IDs (`a: x->y`, `b: y->z`) and resolving duplicate IDs on incremental `sync_kb` preserve all surviving entries in SQLite.
- Adding or removing sibling KBs invalidates `schema_hash` so `known_library_kbs` self-citation checks match a fresh rebuild.
- Dangling, cyclic, and outside-root symlinks under a KB root never crash `sync_kb`, overflow the stack, or index external files.
- `epistemic_sql.rs` and `epistemic.rs` agree 100% on diamond/cycle-to-root `ReadScope` graphs and trimmed `direct_status` values; `300 -> 301` RTREE upgrade and `date: ""` `DateAsc` sorting are covered by regression tests.
