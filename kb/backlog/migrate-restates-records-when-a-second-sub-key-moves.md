---
id: migrate-restates-records-when-a-second-sub-key-moves
title: Moving a second mapping sub-key must not strand the first
type: backlog_item
kind: bug
priority: medium
rank: 3
status: accepted
---

# Moving a second mapping sub-key must not strand the first

## Problem

Moving a second sub-key out of a mapping changes the mapping's hash, so the records for sub-keys moved earlier go stale and their values are no longer returned.

1. Declare `provenance.agent_confidence` and run `fes migrate`.
2. Declare `provenance.review_note` as well and run `fes migrate` again.
3. `fes meta inline` restores only `review_note`.

The first value stays in the ledger. Found in the cold review of PR #61. It is older than that PR.

## Fix

ADR-0055 3.2 rule 4: restate every record that still gives the mapping's values under the new hash, with `supersedes` naming the old one. Pyrite's converter does this in `_restated`.

## Acceptance Criteria

- [ ] After the steps above, both values are returned and `fes meta inline` restores both.
- [ ] The old records read as `history`, not `stale`.
