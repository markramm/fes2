---
id: m3-commit-move-delete-and-index-lock-retry
title: "M3.x: Fix fes commit on deleted and moved entries, preserve meta history on delete, and retry .git/index.lock"
type: backlog_item
summary: "Fix fes commit so deleted entries commit cleanly, moved entries stage removal of their old path without creating duplicate IDs in HEAD, .git/index.lock contention retries with backoff, and fes delete retains .kb/meta history unless explicitly purged."
kind: bug
status: accepted
milestone: M3
priority: high
effort: S
rank: 19
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0003
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - git
  - commit
  - p0
---

# M3.x: Fix `fes commit` on deleted/moved entries, preserve `.kb/meta/` history, and retry `.git/index.lock`

## Goal

Ensure path-scoped `fes commit` works reliably across the full entry lifecycle (`create`, `patch`, `move`, `delete`) under concurrent worker activity without leaving duplicate IDs in Git `HEAD`, failing `NotFound` after deletes, or losing append-only audit trails.

## Scope

- **`fes commit` on deleted entries (`crates/fes2-engine/src/ops_commit.rs`):**
  - Resolve deleted `.md` and `.kb/meta/<encoded-id>.jsonl` paths from Git `HEAD`/index state when the entry has already been removed from `idx_entry`, instead of failing with `NotFound`.
- **`fes commit` on moved entries (`ops_write.rs`, `ops_commit.rs`):**
  - Track/resolve `old_rel` when `fes move <id> <new_path>` renames an entry on disk so `fes commit <id>` stages both the removal of `<old_rel>` and the addition of `<new_rel>`, preventing `DUPLICATE_ID` in `HEAD`.
- **`.git/index.lock` contention retry (`ops_commit.rs`):**
  - Add bounded exponential backoff/retry when concurrent workers contend on `.git/index.lock`.
- **Preserve `.kb/meta/` history on `fes delete` (`ops_write.rs`):**
  - Stop unconditionally deleting `.kb/meta/<encoded-id>.jsonl` on `fes delete`; retain the append-only ledger (or append a deletion/tombstone record) unless an explicit `--purge-meta` flag is supplied.

## Acceptance Criteria

- Integration tests verify `fes delete <id>` followed by `fes commit <id>` succeeds and retains `.kb/meta/` history by default (`--purge-meta` removes it when requested).
- Integration tests verify `fes move <id> <new_path>` followed by `fes commit <id>` leaves zero `old_path` remnants in `HEAD` (`git status` clean, single entry ID).
- Concurrent `fes commit` stress tests confirm `.git/index.lock` contention resolves cleanly without spurious failures.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
