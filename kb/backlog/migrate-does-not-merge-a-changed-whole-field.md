---
id: migrate-does-not-merge-a-changed-whole-field
title: Migrating a changed whole field must not merge it with older records
type: backlog_item
kind: bug
priority: high
rank: 0
status: proposed
---

# Migrating a changed whole field must not merge it with older records

## Problem

`fes migrate` adds records for a whole field without retiring the ones still in force, so the ledger can give a value the file never held.

1. Declare `log`, write `log: [x, y]` and run `fes migrate`.
2. Write `log: [y]` in the file and run `fes migrate` again.
3. `fes get --with-meta-fields` returns `log: [x, y]`. The file's `[y]` is gone.

In the same way, a list that replaces a text value is moved out of the file but reads as history behind the older `shape: "value"` record.

Found while implementing [[inline-marks-the-records-it-writes-back]]. It is older than that change, and does not happen when `fes meta inline` ran in between.

## Fix

Pyrite's `move` leaves such a field in the file and reports it as `both`. Do the same, or retire the older records first.

## Acceptance Criteria

- [ ] After the steps above, no read returns a value the file did not hold, and `[y]` is still in the file or the ledger.
- [ ] The same holds when a list replaces a text value.
