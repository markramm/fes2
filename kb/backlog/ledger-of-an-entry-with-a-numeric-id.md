---
id: ledger-of-an-entry-with-a-numeric-id
title: Inline and reads must find the ledger of an entry with a numeric id
type: backlog_item
kind: bug
priority: high
rank: 0
status: proposed
---

# Inline and reads must find the ledger of an entry with a numeric id

## Problem

`fes migrate` turns `id: 2024` into the text `2024` and writes `.kb/meta/2024.jsonl`. `fes meta inline` and reads accept only a text id, so they use the file path instead and look for another ledger.

1. In `n1.md`, write `id: 2024` and `note: v`, declare `note`, and run `fes migrate` in place.
2. `fes meta inline` reports `updated=0` and gives no warning.
3. `fes get n1 --with-meta-fields` does not return `v`. It is only in `2024.jsonl`.

Found in the cold review of [[inline-marks-the-records-it-writes-back]]. `main` did the same before that change.

## Fix

Use one function for the id of an entry everywhere, or have `fes migrate` leave such an entry alone with a warning.

## Acceptance Criteria

- [ ] After the steps above, the value is returned and restored, or it never left the file.
