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

Confirmed by the maintainer on 2027-01-02, with one exception. While another writable KB cannot be read, a worker that holds the active lease on an entry may still renew it (`queue heartbeat`) or release it (`queue release`) by bare id. Otherwise an unrelated KB going down would cost the worker its lease, and a second worker would get the same item. The exception is narrow:

- Only the current holder. Another worker, an expired lease or `--force` is refused.
- Only renew and release. Every other write by bare id is refused, also for the holder.
- Only when the lease itself shows which KB's entry is meant. If the worker also holds a lease on the same id in another KB, or gives a path, the write is refused.

## Acceptance Criteria

- Test: an id in both KBs, one unreadable: `patch`, `move` and `delete` without `--kb` are refused and change nothing; with `--kb alpha` or `alpha:same` they work.
- Test: in the same state, the lease holder can run `queue heartbeat` and `queue release` by bare id. Another worker, other writes by the holder, and a holder with a lease on both copies are refused.
- Reads by id are unchanged.
- fmt, clippy (both feature sets), `cargo test --workspace` (both), check-code-health, pins and `fes lint` green.
