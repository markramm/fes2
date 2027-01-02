---
id: migrate-dry-run-reports-a-damaged-output-ledger
title: A migrate dry run must report the damaged ledger that stops the real run
type: backlog_item
kind: bug
priority: low
rank: 14
status: accepted
---

# A migrate dry run must report the damaged ledger that stops the real run

## Problem

`fes migrate --out` into a directory used before stops when either copy of a ledger has a line it cannot read. With `--dry-run` it reports success.

1. Run `fes migrate kb --out out` for an entry with a ledger, then append `{torn` to the ledger in `out`.
2. `fes migrate kb --out out --force --dry-run` ends with exit code 0.
3. Without `--dry-run`, the same command ends with exit code 1.

Found in the cold review of [[migrate-keeps-ledger-lines-it-cannot-read]]. It is older than that change.

## Fix

Check both copies of each ledger in the dry run as the real run does.

## Acceptance Criteria

- [ ] The dry run and the real run give the same error for a damaged ledger in either copy.
