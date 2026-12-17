---
id: m3-cold-review2-cache-path-migrate-containment-and-write-queue-safety
title: "Cold Review #2 (Safety): cache/leases path traversal guard, migrate --out containment, atomic durable claim rollback, heartbeat/delete-reuse safety"
type: backlog_item
effort: M
kind: bug
milestone: M3
priority: high
rank: 18
status: accepted
---

# Cold Review #2 — Cache Path Validation, Migrate Containment & Write/Queue Safety

Addresses Cold Review #2 High findings (A-H2, A-H3) and Medium/Low findings (A-M1, A-M3, A-M4, A-L1):

1. **Cache DB & `leases.db` path traversal prevention (`schema_validate.rs`, `library_discover.rs`, `library_cache.rs`):** Reject path separators (`/`, `\`), `..`, and control characters in `kb.yaml` `name` and `.fes2-library.toml` `library`, and sanitize the derived cache filename in `compute_cache_db_path` so cache DBs and `leases.db` can never escape `FES2_CACHE_DIR` or cause lease split-brain.
2. **`ops_migrate` & `ops_migrate_pin` containment, meta-merge errors & TOML escaping (`ops_migrate.rs`, `ops_migrate_pin.rs`, `ops_migrate_io.rs`):**
   - Enforce source-root containment for `.fes2-library.toml` `[kbs.*]` paths during migration AND enforce strict `out_root` containment on `dest_dir` before any write/copy.
   - Surface `parse_meta_jsonl` errors in `merge_meta_file_paths` instead of silently returning `Ok(())` and dropping records.
   - Properly quote/escape TOML keys and path strings in `write_library_toml_entries`.
3. **Atomic durable claim rollback (`ops_queue_durable.rs`, `ops_queue_gates.rs`, `ops_queue_workflows.rs`):** If appending the `durable_claim` meta record fails after `exec_patch` mutated `.md`, cleanly roll back the `.md` patch alongside releasing the WAL lease so no task is stranded in `in_progress`.
4. **Queue `heartbeat` parked guard, `--keep-lease` consistency & case-insensitive review target (`ops_queue.rs`, `ops_queue_workflows.rs`):** Enforce `ensure_renewable_claim_state` (rejecting `parked_awaiting`) before `exec_queue_heartbeat` resurrects a WAL lease from a durable claim; keep durable meta release aligned with WAL lease retention on `--keep-lease`; match transitions case-insensitively in `pick_changes_requested_target`.
5. **Non-purged `delete` + `create` ID reuse hygiene (`ops_write.rs`):** When creating an entry whose ID has a leftover tombstoned `.kb/meta/<id>.jsonl` from a prior default `delete`, do not silently inherit old unresolved challenges/verifications (archive/rotate or refuse/require explicit handling cleanly — preserve audit trail without tainting a brand-new entry).

## Acceptance Criteria
- `kb.yaml` `name` and `.fes2-library.toml` `library` containing `/`, `\`, `..`, or control chars are rejected, and `compute_cache_db_path` guarantees cache DB + `leases.db` stay strictly inside `FES2_CACHE_DIR`.
- `ops_migrate` and `ops_migrate_pin` enforce source-root and `--out` containment, propagate `merge_meta_file_paths` JSONL parse errors, and properly quote/escape TOML keys and paths.
- Failed durable-claim meta appends roll back `.md` patch mutations cleanly; `queue heartbeat` enforces `ensure_renewable_claim_state` (rejecting parked items); `pick_changes_requested_target` matches transitions case-insensitively; and `create` after default `delete` never silently inherits stale challenges/verifications.
