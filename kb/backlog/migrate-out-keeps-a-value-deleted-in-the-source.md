---
id: migrate-out-keeps-a-value-deleted-in-the-source
title: Migrating into a used output directory must drop a value deleted in the source
type: backlog_item
kind: bug
priority: low
rank: 0
status: proposed
---

# Migrating into a used output directory must drop a value deleted in the source

## Problem

When the source was never migrated in place, its values are in the entry file and the records are only in the output. If someone deletes a value from the source file, `fes migrate --out` into the same directory leaves its record in force. The output then gives a value that the source no longer has.

1. Declare `note`, write `note: old`, and run `fes migrate kb --out out --force`.
2. Delete the `note:` line from the entry in `kb`.
3. Run `fes migrate kb --out out --force`. In `out`, `meta_fields` still gives `note: old`.

Found in the cold review of [[meta-fields-reads-two-sources-that-share-a-url]]. It is older than that change.

## Fix

Not decided. The record may also have been added by hand in the output, so only one that `fes migrate` wrote there, and that the source's ledger lacks, can be retired.

## Acceptance Criteria

- [ ] After the steps above, `out` gives no value for `note`.
- [ ] A record that someone added by hand in the output stays in force.
