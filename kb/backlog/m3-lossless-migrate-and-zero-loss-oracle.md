---
id: m3-lossless-migrate-and-zero-loss-oracle
title: "M3.x: Lossless fes migrate — stop dropping sources, fields, statuses, and relations, preserve YAML formatting, and gate on zero-loss oracle"
type: backlog_item
summary: "Eliminate silent data loss in fes migrate (sources truncation, stripped unextracted fields, retest_after stripping, reset task statuses, truncated claims/updates, clobbered .kb/meta ledgers, collapsed relation names, and full YAML re-serialization) and gate M3 on a zero-loss round-trip oracle."
kind: bug
status: accepted
milestone: M3
priority: critical
effort: L
rank: 17
subtask_of: m3-migration-and-production-cutover
tracks:
  - adr-0001
  - adr-0002
  - adr-0008
touches:
  - fes2-model
  - fes2-patch
  - fes2-engine
  - fes2-surfaces
tags:
  - m3
  - migrate
  - data-integrity
  - p0
---

# M3.x: Lossless `fes migrate` and zero-loss round-trip oracle

## Goal

Ensure `fes migrate` preserves 100% of legacy v1 frontmatter data, source citations, task states, relation semantics, timestamps, and user formatting across large multi-KB production corpora, gating M3 cutover on a verifiable zero-loss oracle rather than `schema_validation` error counts alone.

## Scope

- **Preserve all sources & metadata (`crates/fes2-engine/src/ops_migrate_meta.rs`):**
  - Remove `sources.iter().take(5)` truncation so every source entry is retained.
  - Preserve all source fields instead of discarding fields outside title/url/publisher/date/tier.
  - Stop truncating claim values/spans (140/240 chars) and update summaries (180 chars); preserve historical timestamps instead of substituting `Utc::now()`; stop auto-downgrading non-`.gov` press citations lacking an explicit `tier` key to Tier-3 review notes.
- **Audit `STRIP_KEYS` / `WORK_LOG_KEYS` & task protocol bindings (`ops_migrate_transform.rs`, `ops_migrate_logs.rs`, `ops_migrate_schema.rs`):**
  - Never strip unextracted fields (such as `event_date_claim`).
  - Keep `retest_after` as a structured frontmatter field rather than converting it into prose `work_log`, and bind `retest_after`, `parked_awaiting`, `blocked_by`, and `assignee` in synthesized `task_claimable_protocols`.
- **Preserve task statuses, typed relations & protocols (`ops_migrate_transform.rs`, `ops_migrate_schema.rs`):**
  - Stop `map_task_status` from resetting unrecognized or terminal statuses (`backlog`, `in-progress`, `claimed`, `dropped`, `decided`, etc.) to `"open"`; preserve observed statuses in the synthesized `kb.yaml` state machine or refuse unknown statuses explicitly.
  - Preserve v1 typed `relations:` names rather than collapsing them to `related` with a 220-char comment, retain non-slug links, synthesize protocol bindings (`temporal`, `locatable`, `quantifiable`, `connective`) from v1 presets/field types, and honor `read_only` from v1 config.
- **Safety, idempotency & byte preservation (`ops_migrate_*.rs`, `fes2-index/src/fs_scan.rs`):**
  - Merge `.kb/meta/<encoded-id>.jsonl` instead of overwriting existing ledgers on re-run (`write_meta_file`).
  - Make `is_git_dirty` fail closed on non-git KBs when `--in-place` is passed without `--force`.
  - Copy/report skipped files in `--out`, and align nested `README.md` walk predicates between `ops_migrate_types.rs` and `fes2-index/src/fs_scan.rs`.
  - Replace full `BTreeMap` `serde_yaml` re-serialization on migrated entries with byte-preserving `fes2-patch` removals (and/or archive a verbatim `v1_raw` snapshot in `.kb/meta/`).
- **Zero-loss round-trip oracle:**
  - Add an automated migration oracle test asserting every v1 frontmatter key/value survives in `v2 frontmatter ∪ .kb/meta/`.

## Acceptance Criteria

- Migrating a multi-KB corpus with >5 sources per entry, `event_date_claim`, `retest_after`, custom task statuses, typed relations, non-`.gov` press citations, and inline YAML comments passes the zero-loss oracle with 0 dropped records and 0 silent status resets.
- Re-running `fes migrate` merges `.kb/meta/*.jsonl` idempotently without clobbering prior records, `--in-place` refuses non-git KBs unless `--force` is passed, and `--max-entries` / `--out` handle skipped files safely.
- `cargo fmt`, `check-code-health`, `clippy -- -D warnings`, `cargo test --workspace`, and `fes lint` are green.
