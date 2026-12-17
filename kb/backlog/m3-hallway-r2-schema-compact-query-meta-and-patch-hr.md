---
id: m3-hallway-r2-schema-compact-query-meta-and-patch-hr
title: "Hallway R2: compact fes schema summaries, query --has-meta filter, patch --append-section HR placement, and cold-copy options"
type: backlog_item
kind: feature
status: accepted
milestone: M3
priority: medium
rank: 23
effort: M
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0002
  - adr-0005
tags:
  - m3
  - schema
  - query
  - patch
  - orient
  - hallway-test
  - ux
---

# Hallway R2: compact `fes schema` summaries, `query --has-meta`, `patch --append-section` HR placement, and `--cold-copy` options

## Goal

Fix the remaining `fes schema`, `fes query`, `fes patch`, and `fes orient --cold-copy` ergonomic rough edges discovered during Round-2 hallway testing.

## Scope

1. **Compact `fes schema` when `-t/--type` is omitted:**
   - While `fes schema -k <kb> -t <type>` is clean, bare `fes schema -k <kb>` still dumps ~91 KB of uncollapsed inferred `select[...]` value lists and verbose `Object{...}` property lists on large migrated KBs. Apply the same bounded `select[N values]` / `--compact` / `--summary` treatment introduced in `fes orient`, with `--verbose` to expand full inferred enums.
2. **Query filtering by `.kb/meta/` presence/kind (`fes query --has-meta` / `--meta-kind`):**
   - Agents searching for entries with historical `pass_log` or `verification` records currently cannot filter via `fes query` and have to grep `.kb/meta/*.jsonl` on disk. Add `--has-meta` / `--meta-kind <KIND>` filtering to `fes query`.
3. **`fes patch --append-section` trailing horizontal-rule (`---`) placement:**
   - Appending a bullet to a section that ends with a `---` separator before the next heading currently inserts text *after* the `---` instead of inside the section body before the divider. Detect a trailing thematic break immediately preceding the next heading and insert appended content before it cleanly.
4. **`--cold-copy` optional appendix list & default uncapped/higher budget:**
   - Document stripped sections in `fes orient --help`, allow stripping `## Sources` (which may carry tier/companion-piece editorial notes) via schema/flag in `--cold-copy`, redact internal identifiers (`entry_ref`, `path`, `id`, `epistemic`) consistently in `--cold-copy --json`, and allow `--cold-copy` to default to full prose (or a higher budget ceiling) so multi-thousand-word manuscripts do not require guessing `--budget 30000`.

## Acceptance Criteria

- `fes schema -k <kb>` prints a bounded summary by default without 90 KB+ enum dumps, while `--verbose` expands full enums.
- `fes query --has-meta pass-log` (or `--meta-kind`) returns matching entries without filesystem scanning.
- `fes patch --append-section` inserts content above a section-closing `---` horizontal rule when present.
- `fes orient --help` documents `--cold-copy` stripped sections, with optional `## Sources` stripping and clean `--json` blind-review redaction.
