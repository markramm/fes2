---
id: migrate-does-not-merge-a-changed-whole-field
title: Migrating a changed whole field must not merge it with older records
type: backlog_item
kind: bug
priority: high
rank: 3
status: accepted
---

# Migrating a changed whole field must not merge it with older records

## Problem

`fes migrate` adds records for a whole field without retiring the ones still in force, so the ledger can give a value the file never held.

1. Declare `log`, write `log: [x, y]` and run `fes migrate`.
2. Write `log: [y]` in the file and run `fes migrate` again.
3. `fes get --with-meta-fields` returns `log: [x, y]`. The file's `[y]` is gone.

In the same way, a list that replaces a text value is moved out of the file but reads as history behind the older `shape: "value"` record.

Found while implementing [[inline-marks-the-records-it-writes-back]]. It is older than that change. It does not happen when a `fes meta inline` that marks its records ran in between.

It does happen when the inline in between came from an earlier release, which wrote no marks:

1. With the earlier release, write `log: [one, z]`, run `fes migrate` and `fes meta inline`.
2. Edit the file to `log: [two, z]`.
3. With the current release, run `fes meta inline`, `fes migrate` and `fes meta inline`. The file has `log: [one, z, two]`.

Running the current `fes meta inline` once before the edit avoids this.

## Fix

Pyrite's `move` leaves such a field in the file and reports it as `both`. Do the same, or retire the older records first.

## Acceptance Criteria

- [ ] After the steps above, no read returns a value the file did not hold, and `[y]` is still in the file or the ledger.
- [ ] The same holds when a list replaces a text value.
