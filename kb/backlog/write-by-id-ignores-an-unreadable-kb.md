---
id: write-by-id-ignores-an-unreadable-kb
title: A write by id can edit the wrong copy when another KB cannot be read
type: backlog_item
summary: "An id in two KBs is refused as ambiguous, but edits the readable copy when the other KB is locked."
effort: S
kind: bug
priority: medium
rank: 1
status: accepted
touches:
  - fes2-engine
tags:
  - hardening
  - trust
---

# A write by id can edit the wrong copy when another KB cannot be read

## Problem

Found while fixing `write-needs-a-kb-name-when-one-is-unreadable`. KBs `alpha` and `beta` both hold an entry `same`. `fes patch same` is refused, because the entry exists in both. When `beta` cannot be read, the same command edits the copy in `alpha`, even as `fes -C beta patch same`. The lookup only searches the KBs it can read.

## Proposal

For the maintainer to decide:

- Refuse when the index still has the id in an unreadable KB, and name that KB. This misses entries that were never indexed.
- Or refuse every write by bare id while a writable KB cannot be read. This is safe, but stops edits that are not in doubt.

## Decision

The second option, by the maintainer on 2026-12-31: refuse every write by bare id while a writable KB cannot be read, and name that KB. A write that names its KB (`--kb alpha` or `alpha:same`) still works. This matches the rule for writes without `--kb` from PR #76.

## Acceptance Criteria

- Test: an id in both KBs, one unreadable: `patch`, `move` and `delete` without `--kb` are refused and change nothing; with `--kb alpha` or `alpha:same` they work.
- Reads by id are unchanged.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
