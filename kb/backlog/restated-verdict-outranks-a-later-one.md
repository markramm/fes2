---
id: restated-verdict-outranks-a-later-one
title: A verdict that inline restates can outrank a later one in fes claims
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - meta
---

# A verdict that inline restates can outrank a later one in fes claims

## Problem

Take claim `c1` with two verifications. `r-1` has verdict `wrong` and data `outcome: wrong`, `read: cached`. `r-2` is later and has `outcome: verified`. Only `claims[].outcome` is declared. `fes meta inline` writes `outcome: verified` to the file, marks both records, and restates `read` from `r-1` in a new record. That record keeps the verdict `wrong`, and it is now the only one in force. `fes claims` takes an outcome from a verdict, so it gives `wrong`, not stale, though the file says `verified`.

It needs no timestamp, and it is older than the work on [[moved-values-beside-a-timestamp-cannot-be-restored]], whose review found it.

## Proposal

Decide what a partly restated check still says. Either it drops its verdict when the sub-key the verdict stands for (`outcome`) is in the file, or `fes claims` prefers the file's own `outcome` to a verdict.

## Acceptance Criteria

- [ ] `fes claims` gives `verified` for `c1` before and after the inline.
