---
id: a-patch-from-an-old-list-can-still-write-an-old-check
title: A patch from an old list can still write an old check
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
tags:
  - meta
---

# A patch from an old list can still write an old check

## Problem

PR #88 keeps `fes patch --set sources=...` from writing a check that only an older record gave. Two cases remain. Both were reproduced by hand on the branch of #88. By reading the code, `main` has them too.

1. **A newer value in the file is replaced.** Read `meta_fields` with `verified: true` for a source, edit its title and patch. Write `verified: false` for it in the file by hand, then repeat the patch. The file says `verified: true`, without a warning. `--expect-hash` prevents this, because the file changed.
2. **The key of the item changed.** A source has no `id:` and a record gives `verified: true`. Change its `url` in the list that was read. `--set` is refused and suggests `--remove sources=<old url>`. Do that and repeat the `--set`: the file has `verified: true` on the edited source. Not tried: the same after adding an `id:` or renaming the `id` of a claim.

Related: after an edit of a source with an `id:` whose record names only its URL, every source with that URL is protected. A list that leaves out one that was never checked is refused, and its first check is removed when the same patch edits it.

## Proposal

Decide for each what the patch should do. In case 1 the payload may be a deliberate change, so a warning may be enough. In case 2 the ledger does not say that the new item is the old one.

## Acceptance Criteria

- [ ] Neither case writes a check that was made for other content without a warning.
- [ ] A check that a person writes by hand is not lost without a warning.
