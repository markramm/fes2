---
id: m3-shadow-migrate-root-default-path-and-long-id-meta
title: "Shadow blocker: fix migrate root default_path '/{id}.md' and long-ID (>180 char) meta ledger loss"
type: backlog_item
kind: bug
status: proposed
milestone: M3
priority: high
rank: 16
effort: S
touches:
  - fes2-engine
  - fes2-model
tracks:
  - adr-0001
  - adr-0002
tags:
  - m3
  - migrate
  - shadow-trial
  - blocker
---

# Shadow blocker: fix `migrate` root `default_path` `'/{id}.md'` and long-ID (`>180` char) meta ledger loss

## Goal

Unblock shadow and production `fes migrate` runs on root-level v1 KBs (`subdirectory: ""`) and prevent silent metadata loss when existing v1 entries have IDs exceeding 180 characters.

## Scope

1. **Root-level v1 KBs (`subdirectory: ""` in `ops_migrate_schema.rs`):**
   - When a v1 `kb.yaml` type places entries directly at the KB root (`subdirectory: ""`), schema synthesis emits `default_path: "/{id}.md"` (leading `/`).
   - `schema_validate` rejects that generated `kb.yaml` with `SCHEMA_MISMATCH: default_path '/{id}.md' must be a relative path contained within the KB root`, causing `fes migrate --out` and `fes migrate --in-place` to fail completely.
   - Fix `resolve_type_default_path` / `build_type_spec` to emit `"{id}.md"` (no leading slash) whenever the trimmed subdirectory is empty, and preserve filename templates (`file_pattern`, e.g. `{date}--{slug}.md`) if present.
2. **Long entry IDs (`>180` chars) dropping `.kb/meta/` ledgers:**
   - During migration of a 7,877-entry v1 research KB, entries whose existing IDs exceeded 180 characters had frontmatter claims/sources/logs stripped while their `.kb/meta/<encoded-id>.jsonl` file was skipped with a warning (`entry id exceeds 180 characters`), losing extracted metadata.
   - Either map long IDs deterministically to bounded-length `.kb/meta/` filenames (e.g., prefix + cryptographic hash while retaining the full `entry_id` inside each JSONL record, shared across `meta`, `sync`, `lint`, `orient`, `migrate`, and `commit`) or refuse to strip frontmatter keys when a meta ledger cannot be written.

## Acceptance Criteria

- `fes migrate --out` on a v1 KB with `subdirectory: ""` produces `default_path: "{id}.md"` without leading `/` and passes `fes lint` without `SCHEMA_MISMATCH`.
- Migrating entries with IDs longer than 180 characters preserves 100% of extracted `.kb/meta/` records with zero dropped ledgers and round-trips through `fes sync`, `fes meta list`, and `fes commit`.
