---
id: hallway-migrate-mixed-scalar-coercion-and-summary-polish
title: Coerce mixed scalar frontmatter fields in fes migrate and show full summary in text mode
type: backlog_item
summary: "Normalize mixed integer/string YAML values (e.g. unquoted era: 2025 alongside string eras) to strings when fes migrate infers type text, and surface tier3_downgrades and out_of_scope_links in text output."
effort: XS
kind: bug
milestone: M3
priority: medium
rank: 3
status: accepted
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0001
  - adr-0002
  - adr-0005
tags:
  - hallway
  - migration
---

# Coerce mixed scalar frontmatter fields in fes migrate and show full summary in text mode

## Context

Identified during the 16k `sample-hallway-kb` `fes migrate` diagnostic (`1,547` migrated entries had `2` `schema_validation` errors on `sample-kb:person-alpha` and `sample-kb:person-beta` due to unquoted `era: 2025` alongside `era: 2025-q1`) and the post-merge hallway test (`local-hallway-feedback/2026-12-16-post-merge-migrate-epistemics.md`).

## Scope

1. **Mixed scalar coercion during `fes migrate`:**
   - After synthesizing per-type `kb.yaml` field types, if a field's inferred `FieldType` is `Text` (because entries in that type mix numbers/booleans and strings), coerce non-string scalar values (`2025` -> `"2025"`) in the cleaned `.md` frontmatter so migrated KBs pass `lint --rule schema_validation` with `0` errors.
2. **Complete `fes migrate` text summary:**
   - Print `tier3_downgrades` and `out_of_scope_links` in `fes migrate --format text` output so operators do not need `--json` to see them.

## Acceptance Criteria

- Migrating `sample-hallway-kb` (including `sample-kb:person-alpha` and `person-beta`) produces `0` `schema_validation` errors under `fes lint --rule schema_validation`.
- `fes migrate` text output surfaces `tier3_downgrades` and `out_of_scope_links`.
