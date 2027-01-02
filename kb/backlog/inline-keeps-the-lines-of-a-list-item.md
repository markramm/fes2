---
id: inline-keeps-the-lines-of-a-list-item
title: fes meta inline turns a timestamp beside a restored list item value into a string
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

# fes meta inline turns a timestamp beside a restored list item value into a string

## Problem

`fes meta inline` writes the whole list again. In `claims`, `at: 2026-01-01T10:00:00+02:00` becomes `at: "2026-01-01T10:00:00+02:00"`, and the keys of each item are sorted. The quoted time is another value: it is hashed as written, and a plain one in UTC. So a check of the list made before (`fes meta verify --target field:claims`) goes stale although nobody changed a claim. One value to restore is enough to rewrite every item of the list.

Inline restates the records that give moved values, so those stay in force. But it writes the entry file first. If the process is killed before it writes the ledger, the next inline finds the value in the file, calls its record stale and does not mark it.

Found in the work on [[moved-values-beside-a-timestamp-cannot-be-restored]]. It is the same fault as [[moving-a-sub-key-keeps-the-lines-beside-it]], which is about mappings.

## Proposal

Add only the lines of the sub-key to the item, as `try_surgical_strip_list_item_subkeys` removes only those lines.

## Acceptance Criteria

- [ ] `fes meta inline` leaves every other line of a block list as it was, byte for byte.
- [ ] A check of the whole list is still fresh after it.
