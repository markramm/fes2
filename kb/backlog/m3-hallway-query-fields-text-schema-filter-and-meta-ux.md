---
id: m3-hallway-query-fields-text-schema-filter-and-meta-ux
title: "Hallway: render query --fields in text, add schema -t and query --facets-only, fix migrated [SUPERSEDED] chain & meta/dry-run UX"
type: backlog_item
kind: feature
status: proposed
milestone: M3
priority: medium
rank: 21
effort: M
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0005
tags:
  - m3
  - query
  - meta
  - schema
  - hallway-test
  - ux
---

# Hallway: render `query --fields` in text, add `schema -t` and `query --facets-only`, fix migrated `[SUPERSEDED]` chain & `meta`/dry-run UX

## Goal

Eliminate the mid-severity CLI ergonomics traps uncovered across M3 hallway testing in `query`, `schema`, `meta`, `move`, and `--dry-run` output.

## Scope

1. **`fes query` text projection & facet-only queries:**
   - Render `--fields` and `--include-fields` concisely per hit in `--format text` (instead of silently ignoring them until `-j/--json` is passed).
   - Add `--facets-only` (or allow `--limit 0` when `--group-by` is set) so faceted queries do not force printing hit rows; clarify/align `--limit 0` semantics across `query` and `queue`.
2. **`fes schema -t/--type <TYPE>`:**
   - Allow filtering `fes schema` to a single entry type (`-t/--type`) and separate required/protocol fields ahead of inferred legacy fields.
3. **Migrated `.kb/meta/` `[SUPERSEDED]` chain & `meta log` echo:**
   - In `fes meta list`, migrated multi-claim entries (`26` records) render `25/26` distinct claim/source verifications as `[SUPERSEDED by m-mig-...]` because all migrated verifications landed with `target: entry`. Use distinct scoped targets during migration or require explicit `supersedes` links instead of auto-superseding distinct `entry`-level verifications.
   - Make `fes meta log` print only the newly appended record (plus total count) rather than dumping multi-KB historical JSON blobs on every write, and add `--compact`/`--summary` to `fes meta list`.
4. **Dry-run & worker-lease discoverability polish:**
   - Include `(dry-run)` in `fes create`, `fes patch`, and `fes delete` `--dry-run` header lines (matching `fes commit --dry-run`), add `--dry-run` support to `fes move`, and include a `release --worker <WORKER>` hint (or accept `--worker` alias on `orient`) in `orient --claim` output.

## Acceptance Criteria

- `fes query --fields ...` displays projected field values in `--format text`, and `--group-by --facets-only` returns facets cleanly without hit rows.
- `fes schema -k <kb> -t <type>` inspects a single type cleanly without dumping sibling types.
- Distinct migrated claim/source `.kb/meta/` verifications remain `[FRESH]` unless explicitly superseded, and `fes meta log` prints a concise confirmation rather than reprinting all historical records.
- `create`/`patch`/`delete` dry-runs clearly label `(dry-run)` in headers and `fes move` supports `--dry-run`.
