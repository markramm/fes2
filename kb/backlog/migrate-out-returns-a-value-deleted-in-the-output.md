---
id: migrate-out-returns-a-value-deleted-in-the-output
title: Migrating over an entry deleted in the output must return its values
type: backlog_item
kind: bug
priority: low
rank: 12
status: accepted
---

# Migrating over an entry deleted in the output must return its values

## Problem

A deletion marker that only the output directory holds stays in force after `fes migrate --out` writes the entry there again. The values the source moved to its ledger are then missing in the output.

1. Declare `note`, write `note: old`, run `fes migrate kb --in-place --force`, then `fes migrate kb --out out --force`.
2. Append a deletion marker (`work_log`, `verdict: "deleted"`) to the ledger of the entry in `out`, as a delete does.
3. Run `fes migrate kb --out out --force`. The entry is in `out`, but `note` is not.

Found in the cold review of [[migrate-keeps-ledger-lines-it-cannot-read]]. It is older than that change.

## Fix

Give the source records again after the marker, as is done for a value that an inline in the output retired.

## Acceptance Criteria

- [ ] After the steps above, both copies give `note: old`.
- [ ] A record that someone superseded by hand in the output stays out of force.
