---
id: move-carries-the-meta-ledger-to-the-new-id
title: "fes move carries the meta ledger to the new id"
type: backlog_item
summary: "When a move changes an entry's id, its .kb/meta ledger stays under the old id. Move it with the entry."
effort: M
kind: feature
priority: medium
status: accepted
touches:
  - fes2-engine
  - fes2-index
tags:
  - move
  - meta
rank: 16
---

# fes move carries the meta ledger to the new id

## Problem

An entry without `id:` takes its id from its path, so `fes move` changes its id. Its records stay in `.kb/meta/<old-id>.jsonl`: `fes meta list` on the new id is empty, and `fes lint` reports `orphan_meta`. Since PR #63 the move warns about this. Found in the review of that PR.

## Wanted

The ledger moves with the entry, or the move refuses and suggests adding `id:` first. That choice is open.

## Acceptance Criteria

- After a move that changes the id, `fes meta list <new-id>` shows the records and lint reports no `orphan_meta`.
- A ledger already stored under the new id, left by an earlier entry, is neither merged nor overwritten silently. Today the moved entry picks up those records.
- Covers a change of letter case only, on a case-insensitive file system.
- Covers a second file that still has the old id.
- A failure partway never loses records, and says what moved.
- Leases and claims held on the old id are handled or refused.
- `--dry-run` reports the ledger move.
