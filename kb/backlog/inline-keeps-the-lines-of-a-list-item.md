---
id: inline-keeps-the-lines-of-a-list-item
title: fes meta inline writes a whole list again to restore one value
type: backlog_item
effort: M
kind: bug
priority: medium
rank: 0
status: proposed
touches:
  - fes2-engine
  - fes2-patch
tags:
  - meta
---

# fes meta inline writes a whole list again to restore one value

## Problem

To put one sub-key back into one item, `fes meta inline` writes the whole list again. Comments inside the list are lost, and the keys of every item are sorted. A plain date or a timestamp without an offset gets quotes. `fes migrate` takes only the lines of the sub-key out of a block list, so a move and its undo do not give the same bytes.

Found in the work on [[moved-values-beside-a-timestamp-cannot-be-restored]]. It is older than that change, which made inline keep a plain timestamp with an offset. [[moving-a-sub-key-keeps-the-lines-beside-it]] is the same fault for mappings.

## Proposal

Add only the lines of the sub-key to the item, as `try_surgical_strip_list_item_subkeys` removes only those lines.

## Acceptance Criteria

- [ ] `fes meta inline` leaves every other line of a block list as it was, byte for byte.
