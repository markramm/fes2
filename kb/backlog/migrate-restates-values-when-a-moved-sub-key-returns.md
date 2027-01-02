---
id: migrate-restates-values-when-a-moved-sub-key-returns
title: Moving a sub-key again with a new one must not strand the others
type: backlog_item
kind: bug
priority: low
rank: 9
status: accepted
---

# Moving a sub-key again with a new one must not strand the others

## Problem

When someone writes a new value for a sub-key that was already moved, the mapping's hash changes and the records of its other sub-keys go stale. The next `fes migrate` normally makes them match again. It does not if the same run also moves a newly declared sub-key.

1. Declare `prov.a` and `prov.d`, write `prov: {model: m, a: 1, b: 2, d: 4}` and run `fes migrate`.
2. Add `a: 9` to the file, declare `prov.b` as well, and run `fes migrate` once.
3. Run `fes meta inline`. It restores `a` and `b`, but not `d`.

`d: 4` stays in the ledger as a stale record. If `fes migrate` also runs between the edit and the new declaration, `d` is restored.

Found in the cold review of [[migrate-restates-records-when-a-second-sub-key-moves]]. ADR-0055 3.2 rule 4 only asks to restate records that still give a value, and `d` was already stale when that run began.

## Fix

Before a move, also match records against the mapping without the sub-keys that the ledger already holds a record for. In the steps above, the mapping without `a` has the hash that the record of `d` carries.

## Acceptance Criteria

- [ ] After the steps above, `fes meta inline` restores `a: 9`, `b: 2` and `d: 4`.
- [ ] A record still goes stale when a key that was never moved changes.
