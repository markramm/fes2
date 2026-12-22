---
id: lint-groups-undeclared-fields-on-foreign-kbs
title: Group undeclared-field lint warnings so real errors stay visible
type: backlog_item
summary: "4,774 undeclared-field warnings hide 7 broken links when linting Pyrite's own kb/."
effort: M
kind: feature
priority: medium
rank: 0
status: done
touches:
  - fes2-engine
  - fes2-surfaces
tags:
  - cli
  - hallway-friction
milestone: M4
---

# `fes lint` groups undeclared-field warnings so real errors stay visible

## Decision (2026-12-22)

Accepted for M4, and to be done before v0.1.0, because it changes the lint JSON and that is cheaper before the first release. Group first, as recommended below. No new severity.

## Status (done, 2026-12-22)

An undeclared field is one finding per entry type and field, with `count` and up to 3 `examples`; `--ungrouped` lists every entry. A field that only one entry uses keeps its per-entry finding. `error_count` and `warning_count` count findings, and errors are always listed first. On Pyrite's `kb/` (1,016 entries) that is 180 warnings instead of 4,901, with the 7 broken links on top.

## Problem

Linting a KB written for another tool buries the findings that matter. On Pyrite's `kb/` (1,018 entries, 2026-12-21):

| Finding | Count |
|---|---|
| `undeclared field 'x' on type 'y'` warnings | 4,774 |
| Distinct field and type pairs behind them | 50 |
| Broken links (errors) | 7 |

A reader has to know to pass `--min-severity error` or `--rule broken_link` to find the 7 errors.

## Scope

- Report undeclared fields once per type and field, with a count and a few example entries, instead of once per entry.
- Or lower them to an informational level when `kb.yaml` has unrecognized top-level keys such as `kb_type`, which marks a KB written for another tool. This needs a severity below `warning`, which does not exist today.
- Decide what `warning_count` means once findings are grouped, since CI gates may read it.

Recommendation: group first. It helps every KB and needs no new severity.

## Acceptance Criteria

- `fes lint` on a KB with thousands of undeclared-field uses prints one finding per type and field, each with its count.
- Errors are listed before warnings, or are otherwise visible without a flag.
- The individual entries can still be listed on request.
- `docs/json-contracts.md` describes the grouped finding and what the counts mean.
