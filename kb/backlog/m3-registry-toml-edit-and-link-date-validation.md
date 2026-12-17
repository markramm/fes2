---
id: m3-registry-toml-edit-and-link-date-validation
title: "M3 follow-up: toml_edit registry preservation, link/date validation, and markdown parity"
type: backlog_item
summary: "Capture deferred m3-5 Stage 2 UX and validation polish: toml_edit comment preservation + advisory config lock, kb add --force/duplicate-path guards, link/date pre-write validation, tags JSON hits omission, library list/untrust, and full markdown coverage."
effort: S
kind: feature
milestone: M3
priority: low
rank: 32
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
  - fes2-model
tracks:
  - adr-0002
  - adr-0003
tags:
  - m3
  - registry
  - ux
  - validation
---

# M3 follow-up: `toml_edit` registry preservation, `link`/`date` validation, and Markdown parity

## Goal

Polish remaining non-blocking UX, validation, and output-shape edge cases identified during Stage 2 review and hallway testing of `[[m3-5-registry-cli-and-daily-ux-ergonomics]]`.

## Scope

- **TOML Registry Ergonomics (`fes2-engine`):**
  - Use `toml_edit` for `fes kb add|remove|discover` and `fes library trust` so `#` comments, whitespace, inline tables, and key order survive edits untouched, guarded by an advisory `<config>.lock` write lock.
  - Add `--force` / `--replace` guard when `fes kb add` targets an existing KB name and reject/warn on duplicate canonical path aliases under another name.
  - Add `fes library list` and `fes library untrust`.
- **Pre-Write Target & Date Validation (`fes2-engine`, `fes2-model`):**
  - Validate `<DST>` existence and `target_types` compatibility in `fes link` (with an optional `--force` escape hatch for intentional forward links).
  - Validate `type: date` field values against ISO-8601 (`YYYY-MM-DD` / RFC3339) during `fes create`, `fes patch`, and `fes lint`.
- **Surface Output Polish (`fes2-surfaces`):**
  - Omit `"hits"` (or set `hits: []`) from `fes tags --format json` when listing tag facets only.
  - Expand `--format markdown` rendering across all remaining `QueueOutcome` variants and surface `body_truncated`, `compromised_premises`, `contradicted_by`, `lease`, `meta_tail`, and `left_out` details consistently.

## Acceptance Criteria

- Registry commands preserve existing comments and inline TOML tables under concurrent writes, and `fes kb add` refuses accidental overwrites without `--force`.
- `fes link` and `type: date` fields fail fast on invalid targets/dates unless explicitly overridden, and `fes tags --format json` does not emit a dummy single hit.
