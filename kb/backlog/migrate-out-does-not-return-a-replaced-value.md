---
id: migrate-out-does-not-return-a-replaced-value
title: Migrating into a used output directory must not return a replaced value
type: backlog_item
kind: bug
priority: medium
rank: 10
status: accepted
---

# Migrating into a used output directory must not return a replaced value

## Problem

`fes migrate --out` merges the source ledger into the one already in the output directory by record id. A record found there keeps its place, so a newer record that only the output holds still wins.

1. Declare `note`, write `note: one` and run `fes migrate kb --out out --force`.
2. Write `note: two` and run it again.
3. Write `note: one`, run `fes migrate kb --in-place --force`, then `fes migrate kb --out out --force`.
4. The source gives `note: one`. The output gives `note: two`.

Found in the cold review of [[inline-marks-the-records-it-writes-back]]. `main` did the same before that change.

## Fix

The output's entry files are replaced, so records that an earlier run wrote there and the source lacks should not stay in force. Keep records added by hand.

## Acceptance Criteria

- [ ] After the steps above, both copies give `note: one`.
- [ ] A record added by hand in the output directory is kept.
