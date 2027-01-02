---
id: migrate-out-inline-keeps-values-replaced-by-hand
title: Inlining into a used output directory must not return a value replaced by hand
type: backlog_item
kind: bug
priority: low
rank: 11
status: accepted
---

# Inlining into a used output directory must not return a value replaced by hand

## Problem

`fes migrate --out --inline` plans its records from the source ledger. A record that someone superseded by hand in the output is still in force in the source, so it can be restated in the output and come back.

1. Declare `prov.a` and `prov.b`, write `prov: {model: m, a: 1, b: 2}`, run `fes migrate kb --in-place --force`, then `fes migrate kb --out out --force`.
2. In the ledger in `out`, append a record by another author that supersedes the one for `a` and gives `a: 5`.
3. Declare only `prov.b` in `kb` and run `fes migrate kb --out out --force --inline`.
4. Declare both again in `out`. The entry there gives `a: 1`, and the record with `a: 5` is stale.

Found in the cold review of [[migrate-keeps-ledger-lines-it-cannot-read]]. It is older than that change.

## Fix

Plan the restated records from what is in force in the output, not in the source.

## Acceptance Criteria

- [ ] After the steps above, the entry in `out` gives `a: 5` and nothing is stale.
