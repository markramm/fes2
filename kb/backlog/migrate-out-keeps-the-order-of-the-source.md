---
id: migrate-out-keeps-the-order-of-the-source
title: "Migrating into a used output directory must keep the source's order"
type: backlog_item
kind: bug
priority: low
rank: 13
status: accepted
---

# Migrating into a used output directory must keep the source's order

## Problem

When both copies of a ledger hold the same records in another order, `fes migrate --out` leaves the output in its own order. The order decides the order of a list and which text value is read.

1. Declare `log`, write `log: [x, y]` and run `fes migrate kb --out out`.
2. Write `log: [y, x]`, run `fes migrate kb --in-place --force`, then `fes migrate kb --out out --force`.
3. The source gives `[y, x]`. The output gives `[x, y]`.

Found in the cold review of [[migrate-keeps-ledger-lines-it-cannot-read]]. It is older than that change. See also [[migrate-out-does-not-return-a-replaced-value]].

## Fix

In `merge_ledger_copies`, give a record again when the one that stands for it comes before a record that the source has earlier for the same field.

## Acceptance Criteria

- [ ] After the steps above, both copies give `[y, x]`.
- [ ] The same holds for a text value that returns to an earlier one.
- [ ] Running it again adds nothing.
