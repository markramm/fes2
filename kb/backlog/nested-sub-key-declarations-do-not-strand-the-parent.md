---
id: nested-sub-key-declarations-do-not-strand-the-parent
title: A sub-key declared under a declared parent must not strand the parent
type: backlog_item
kind: bug
priority: low
rank: 15
status: accepted
---

# A sub-key declared under a declared parent must not strand the parent

## Problem

`meta_fields` accepts `prov.deep` and `prov.deep.b` together. A value recorded for the parent cannot be restored once inline has created the parent for the nested sub-key.

1. Declare `prov.deep`, write `deep: {c: 1}` under `prov`, and run `fes migrate`.
2. Declare `prov.deep.b` instead, write `deep: {b: x}` and run `fes migrate`.
3. Run `fes meta inline`, declare `prov.deep` again, and run `fes meta inline`.

Nothing is written. The record that holds `c: 1` is reported as stale. The value is still in the ledger.

Found in the cold review of [[inline-marks-the-records-it-writes-back]]. `main` did the same before that change.

## Fix

Refuse a declaration that is a prefix of another, as whole and sub-key declarations of one field are already refused. Or merge a parent's keys that the file lacks.

## Acceptance Criteria

- [ ] After the steps above, `c: 1` is restored, or the second declaration is refused with a clear error.
