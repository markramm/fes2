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

PR #88 keeps `fes patch --set sources=...` from writing a check that only an older record gave. These cases remain. The first two were reproduced by hand on the branch of #88; the others were reported by its cold review. By reading the code, `main` has the first four too.

1. **A newer value in the file is replaced.** Read `meta_fields` with `verified: true` for a source, edit its title and patch. Write `verified: false` for it in the file by hand, then repeat the patch. The file says `verified: true`, without a warning. `--expect-hash` prevents this, because the file changed.
2. **The key of the item changed.** A source has no `id:` and a record gives `verified: true`. Change its `url` in the list that was read. `--set` is refused and suggests `--remove sources=<old url>`. Do that and repeat the `--set`: the file has `verified: true` on the edited source. Not tried: the same after adding an `id:` or renaming the `id` of a claim.
3. **An explicit null in the file is replaced.** The file has `verified: ~` and a record in force gives `true`. `--set` with an older list that has `true` writes it.
4. **A superseded record and a dropped `id:`.** `r-1` names a source with an `id:` only by its URL, and a record for another URL supersedes it. A `--set` that edits the source and leaves out its `id:` writes the value of `r-1`.
5. **The URL moved and the list was reordered.** Not tried. Two sources share a URL, and a record names one of them, which has an `id:`, only by that URL. One patch changes its URL and swaps the two. The record's `source_index` then points at the other source, so a second patch from the same list may write the check.

The reverse also happens: a first check with the same value as a record whose source was removed is left out, with a warning, for any source with an `id:`.

Related: after an edit of a source with an `id:` whose record names only its URL, every source with that URL is protected. A list that leaves out one that was never checked is refused, and its first check is left out, with a warning, if it equals the old one.

## Proposal

Decide for each what the patch should do. In cases 1 and 3 the payload may be a deliberate change, so a warning may be enough. In the others the ledger does not say that the new item is the old one.

## Acceptance Criteria

- [ ] None of the cases writes a check that was made for other content without a warning.
- [ ] A check that a person writes by hand is not lost without a warning.
