---
id: the-hint-after-a-failed-write-covers-leases-and-meta
title: The hint after a write that hit a damaged index covers the lease and the meta record
type: backlog_item
summary: It names only fes get; a failed queue submit can leave the lease held.
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# The hint after a write that hit a damaged index covers the lease and the meta record

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). When a write hits the damage partway, the hint says to check it with `fes get <id>`. After a failed `fes queue submit`, the new status had reached the file, but the lease was still held and the ledger had no record of the change. `fes get` alone does not show that. The files and the lease were left the same way before that change.

## Wanted

For a queue command the hint also says to check the lease and the ledger, and how to finish or undo the step.

## Acceptance Criteria

- Test: a `queue submit` that hits the damage partway fails with a hint whose commands show the lease and the missing record.
