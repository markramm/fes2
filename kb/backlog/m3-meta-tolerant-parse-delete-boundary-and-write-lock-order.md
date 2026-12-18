---
id: m3-meta-tolerant-parse-delete-boundary-and-write-lock-order
title: "M3.x: Tolerant .kb/meta/ parsing in sync, uniform delete-boundary slicing, write-lock ordering, and TruncatedReadWriteRefused wiring"
type: backlog_item
summary: "Prevent partial JSONL lines from wiping epistemic state, enforce active_records_after_delete across all meta/queue/artifact readers, resolve entry paths inside KbWriteLock, and emit truncated CAS tokens on truncated reads."
effort: S
kind: bug
milestone: M3
priority: high
rank: 1
status: proposed
subtask_of: m3-migration-and-production-cutover
touches:
  - fes2-model
  - fes2-patch
  - fes2-index
  - fes2-engine
tracks:
  - adr-0001
  - adr-0008
tags:
  - m3
  - meta
  - reliability
  - cas
  - wave-a
---

# M3.x: Tolerant `.kb/meta/` parsing in sync, uniform delete-boundary slicing, write-lock ordering, and `TruncatedReadWriteRefused` wiring

## Goal

Close four silent correctness and crash-recovery bugs uncovered by the cross-model architecture review:

1. **Tolerant `.kb/meta/` JSONL parsing everywhere during reads & sync:** `crates/fes2-index/src/sync.rs` (`sync_meta_files`) and `fs_scan.rs` (`read_entry_meta_records`) call strict `fes2_patch::parse_meta_jsonl` wrapped in `.unwrap_or_default()`. One truncated trailing line in `.kb/meta/<id>.jsonl` wipes all `idx_verification` rows and clears `open_challenges` (falsely clearing `Contested`). Switch read/sync paths (`sync.rs`, `fs_scan.rs`, `ops_meta.rs`, `ops_read_meta.rs`, `ops_queue_durable.rs`) to `fes2_model::parse_meta_jsonl_tolerant` (logging/surfacing corrupt-line counts cleanly), reserving strict parse failure exclusively for `fes lint --rule corrupt_meta`.
2. **Uniform delete-boundary slicing (`active_records_after_delete`):** `ops_queue_durable.rs`, `ops_meta.rs`, and `ops_artifact.rs` currently parse `.kb/meta/` without slicing after `verdict: "deleted"` tombstones, allowing a deleted-and-recreated entry ID to resurrect stale `durable_claim` or verification records. Centralize active-record loading behind one helper applying `active_records_after_delete`.
3. **Lock-order fix on `ops_write.rs`:** Move `locate_entry` inside `KbWriteLock::acquire(handle)` so concurrent `move` cannot pass a stale `rel_path` into `exec_patch_locked`.
4. **Wire up `TruncatedReadWriteRefused`:** When `EntryProjection.body_truncated == true` (from `get --max-lines` or `orient` budget truncation), emit `"truncated:blake3:<hex>"` for `content_hash`/`body_hash` (keeping `frontmatter_hash` real) and reject `"truncated"`/`"truncated:*"` in `verify_patch_cas` on body-mutating ops with `TRUNCATED_READ_WRITE_REFUSED` and an actionable recovery suggestion.

## Acceptance Criteria

- A `.kb/meta/<id>.jsonl` file with a valid verification/challenge followed by a truncated trailing line retains all valid prior records in SQLite (`idx_verification`, `open_challenges`, `epistemic_state`) while `fes lint` still flags the corrupt line.
- Deleting and recreating an entry with the same ID never resurrects prior `durable_claim`, verification, or artifact-linked meta records across queue, meta, or artifact operations.
- `exec_patch` resolves entry paths strictly inside `KbWriteLock`.
- Passing a `content_hash`/`body_hash` obtained from a truncated `get --max-lines` or `orient` read into a body-mutating patch fails with `TRUNCATED_READ_WRITE_REFUSED`, while frontmatter-only patches with `expect_frontmatter_hash` continue to succeed.
- Covered by red-first unit and integration tests across `fes2-index` and `fes2-engine`.
