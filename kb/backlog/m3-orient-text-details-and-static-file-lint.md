---
id: m3-orient-text-details-and-static-file-lint
title: "M3 follow-up: itemized orient text output, missing heading left_out, and static file path lint"
type: backlog_item
summary: "Capture deferred m3-3 Stage 2 UX and lint polish: itemized text-mode left_out and keep fields, missing #heading left_out diagnostics, static lint warning for escaping source: file paths, and starter orient DSL discoverability."
effort: S
kind: feature
milestone: M3
priority: high
rank: 19
status: proposed
touches:
  - fes2-engine
  - fes2-surfaces
tracks:
  - adr-0003
  - adr-0005
tags:
  - m3
  - orient
  - ux
  - lint
---

# M3 follow-up: itemized `orient` text output, missing `#heading` `left_out`, and static file-path lint

## Goal

Polish remaining non-blocking UX, diagnostics, and discoverability feedback identified during Stage 2 review and hallway testing of `[[m3-3-rich-orient-profiles-sources-and-cold-copy]]`.

## Scope

- **Text-Mode `orient` Readability (`fes2-surfaces`):**
  - **Shadow-trial blocker confirmed:** `fes orient <profile> <id> --format text` currently omits `focal.fields` (`keep` frontmatter fields) completely and omits `title`/`subtitle` under `--cold-copy`, blocking retirement of external `orient` wrappers. Render requested `keep` frontmatter fields on focal and linked section entries cleanly in `--format text`.
  - Keep no-arg `fes orient --format text` compact by capping/summarizing per-type field lists by default (observed ~108 KB output across a 4-KB library) and deferring full field catalogs to `fes schema` or `--verbose`.
  - Itemize `left_out` entries (naming dropped sections/items and reasons) in `--format text` instead of only printing a total count.
- **Diagnostics & Static Lint (`fes2-engine`, `fes2-model`):**
  - Record a `left_out` diagnostic entry when `source: file` points to an existing file whose `#heading` selector finds no matching heading.
  - Add an opt-in or static `fes lint` warning flagging static `..` / absolute paths in `orient_profiles` `source: file` definitions before `orient` runtime fails with `OUTSIDE_KB_ROOT`.
- **Discoverability (`fes2-surfaces` / templates):**
  - Coordinate with `[[m4-cli-help-and-discoverability-overhaul]]` so `fes orient --help`, `fes schema`, and starter templates illustrate `siblings`, `hubs`, `file`, `from`, `fallback_glob`, `meta_tail_cap_words`, `priority_kinds`, and `{field}` interpolation.

## Acceptance Criteria

- `fes orient --format text` shows which sections/items landed in `left_out` and displays requested `keep` fields concisely.
- Missing `#heading` targets record a clear `left_out` reason, and `fes lint` surfaces unsafe static `source: file` paths without breaking runtime `OUTSIDE_KB_ROOT` enforcement.
