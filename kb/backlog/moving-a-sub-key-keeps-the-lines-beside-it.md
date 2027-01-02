---
id: moving-a-sub-key-keeps-the-lines-beside-it
title: Moving a sub-key turns a plain timestamp beside it into a string
type: backlog_item
effort: M
kind: bug
priority: medium
rank: 7
status: accepted
touches:
  - fes2-engine
tags:
  - meta
---

# Moving a sub-key turns a plain timestamp beside it into a string

## Problem

When `fes migrate` or `fes meta inline` changes a mapping, it writes the whole mapping again, with each timestamp in quotes:

- `fes migrate` with `provenance.a` declared turns `at: 2026-01-01T10:00:00+02:00` into `at: "2026-01-01T08:00:00Z"`, so the offset is lost too.
- `fes meta inline` turns it into `at: "2026-01-01T10:00:00+02:00"`. That is a different value: a quoted time is hashed as written and a plain one in UTC, so a check of the mapping made before goes stale.

Both also sort the keys of the mapping. Found in the work on `kb-meta-hashes-fields-as-meta-verify-does`. It is older than that change.

## Proposal

Remove or add only the lines of the sub-key, as migrate already does for list items.

## Acceptance Criteria

- [ ] `fes migrate` and `fes meta inline` leave every other line of the mapping as it was, byte for byte.
