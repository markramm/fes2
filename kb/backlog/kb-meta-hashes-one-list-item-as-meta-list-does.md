---
id: kb-meta-hashes-one-list-item-as-meta-list-does
title: kb_meta calls a check of one list item stale
type: backlog_item
effort: S
kind: bug
priority: low
rank: 0
status: proposed
touches:
  - fes2-model
tags:
  - meta
---

# kb_meta calls a check of one list item stale

## Problem

`kb_meta_append` with `target: "field:claims"` and `data: {"item_id": "c1"}` writes a verification with the hash of that one item. `fes meta list` calls it fresh. `kb_meta` hashes the whole list, so it calls the record stale on an unchanged file. Reproduced through MCP. `fes meta verify` has no option that writes such a record.

Found in the work on `kb-meta-hashes-fields-as-meta-verify-does`. It is older than that change.

## Proposal

In `process_entry_or_field_record` (`crates/fes2-model/src/meta/kb_meta.rs`), hash the item that `data.item_id` names, as `evaluate_sha256_field_verification` in `fes2-patch` does. First check what Pyrite does with such a record, since the output of `kb_meta` is shared with it.

## Acceptance Criteria

- [ ] The record is `current` in `kb_meta` until that item changes, and `stale` after.
- [ ] A change to another item of the list leaves it `current`.
