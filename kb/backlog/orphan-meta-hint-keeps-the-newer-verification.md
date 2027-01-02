---
id: orphan-meta-hint-keeps-the-newer-verification
title: The orphan_meta hint keeps the newer verification in force
type: backlog_item
summary: Moving old lines to the end of the live ledger can supersede a newer verification of the same anchor.
effort: S
kind: bug
priority: low
rank: 21
status: accepted
---

# The orphan_meta hint keeps the newer verification in force

## Problem

An entry with `id: 2024` in `n1.md` can have verifications in two ledgers: old ones in `n1.jsonl` and newer ones in `2024.jsonl`. The `orphan_meta` hint of `fes lint` says to move the old lines to the end of the live ledger. It names the fields that both ledgers hold, but not other anchors: `entry`, a heading, a block or a quote.

1. With a release before index v308, verify `#head` of `n1`. The record goes to `n1.jsonl`.
2. Change the text under the heading, and verify `#head` of `2024` with this version.
3. Follow the hint. The old verification is now the last one for `#head`, so it supersedes the newer one, and the entry goes from `verified` to `STALE`.

No record is lost: with the lines in the other order, the state is right again.

Found by a review of [[ledger-of-an-entry-with-a-numeric-id]].

## Fix

Compare the anchors of the verifications in both ledgers too, and name them in the hint. Or say to put the old lines first, after the last line with the verdict `deleted` in the live ledger.

## Acceptance Criteria

- [ ] After the steps above, following the hint leaves the newer verification in force.
