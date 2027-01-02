---
id: migrate-keeps-ledger-lines-it-cannot-read
title: Migrate must keep ledger lines it cannot read
type: backlog_item
kind: bug
priority: medium
rank: 2
status: done
---

# Migrate must keep ledger lines it cannot read

## Problem

`fes migrate` writes the whole ledger again from the records it could parse, so a damaged line is lost. If that line was a torn deletion marker, the records before it come back into force.

1. Declare `note`, write `note: old` and run `fes migrate`.
2. Append the damaged line `{"verdict":"deleted",torn` to the ledger. `fes get --with-meta-fields` now returns nothing, as it should.
3. Declare `n2` as well, write `n2: new` in place of `note`, and run `fes migrate`.
4. `fes get --with-meta-fields` returns `note: old` again.

It also changes `value_hash` in place when the same value moves again under another hash. ADR-0055 3.2 says a record is never edited in place.

Found while implementing [[inline-marks-the-records-it-writes-back]]. It is older than that change.

## Fix

Append to the ledger's bytes, as `fes meta inline` does. Write a new record with `supersedes` instead of changing a hash.

## Acceptance Criteria

- [x] After the steps above, `note` does not come back and the damaged line is still in the ledger.
- [x] `fes migrate` never changes a line that is already in a ledger.

Left to its own ticket: `fes migrate` takes no write lock, so a line that another command adds while it runs can be lost. See [[migrate-takes-the-kb-write-lock]].
