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

PR #88 keeps `fes patch --set sources=...` from writing a check that only an older record gave. These cases remain. The first two were reproduced by hand on the branch of #88; the third and fourth were reported by its cold review. By reading the code, `main` has the first four too.

1. **A newer value in the file is replaced.** Read `meta_fields` with `verified: true` for a source, edit its title and patch. Write `verified: false` for it in the file by hand, then repeat the patch. The file says `verified: true`, without a warning. `--expect-hash` prevents this, because the file changed.
2. **The key of the item changed.** A source has no `id:` and a record gives `verified: true`. Change its `url` in the list that was read. `--set` is refused and suggests `--remove sources=<old url>`. Do that and repeat the `--set`: the file has `verified: true` on the edited source. Not tried: the same after adding an `id:` or renaming the `id` of a claim.
3. **An explicit null in the file is replaced.** The file has `verified: ~` and a record in force gives `true`. `--set` with an older list that has `true` writes it.
4. **A superseded record and a dropped `id:`.** `r-1` names a source with an `id:` only by its URL, and a record for another URL supersedes it. A `--set` that edits the source and leaves out its `id:` writes the value of `r-1`.
5. **The URL moved and the list was reordered.** Reproduced by hand, and new in #88: `main` stays clean. `s1` and `s2` share a URL, and a record names `s1` only by that URL, with `source_index: 0`. Read `meta_fields` once. Change the `url` of `s1` and patch: clean. Reverse the list and patch: clean. Repeat that patch: the file has `verified: true` on the edited `s1`, without a warning, and `fes migrate` makes it a fresh record. Doing both edits in one patch and repeating it gives the same. So does another order, also reproduced by hand: change the title of `s1` and patch, reverse the list and patch, then change the `url` of `s1` and patch. Here the third patch writes the check. After the swap `s2` is at the record's `source_index`, and that clears `s1`.
6. **Removed and appended.** Reproduced by hand. `--remove sources=s1`, then `--append` the edited copy with its old check: the file has the old check. `--append` is not checked at all. For a record that names only the URL this is new in #88, because `main` shows no value to copy; for other records `main` does it too.
7. **A new value beside an old one.** Found by reading the code. One value that no record of the item gave makes the whole check new. If a caller edits a claim and only adds `read` to it in the list it read earlier, the old `outcome` is written with it.
8. **A new check given together with an edit.** Reported by the review of #88. The patch drops it with the old values, and a later patch from the same list, after one more edit, writes it. No record holds that value, so nothing shows that it was made for other content.
9. **A check that was only in the file and was replaced there.** Reported by the cold review of #88, for a ledger with `verified: false` by ann. `--set` a check `false` by cat and keep the list. `--set` `true` by dan, then edit the title: the file is clean. Edit the title in the kept list too and `--set` it: the file has `false` by cat on the edited source, without a warning. No record holds the check by cat, because `--set` replaced it in the file.

The reverse also happens. A first check is left out, with a warning, when it only repeats values of a record that names a URL and matches no source:

- for any source with an `id:`, after the source of the record was removed;
- for `s2`, after an edit of the `url` of `s1` (reproduced by hand), or after an edit of the title of `s1` and a reorder.

Related: after an edit of a source with an `id:` whose record names only its URL, every source with that URL is protected. A list that leaves out one that was never checked is refused, and its first check is left out, with a warning, if it equals the old one.

## Proposal

Decide for each what the patch should do. In cases 1 and 3 the payload may be a deliberate change, so a warning may be enough. In the others the ledger does not say that the new item is the old one.

## Acceptance Criteria

- [ ] None of the cases writes a check that was made for other content without a warning.
- [ ] A check that a person writes by hand is not lost without a warning.
