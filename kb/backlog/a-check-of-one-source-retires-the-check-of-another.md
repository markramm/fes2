---
id: a-check-of-one-source-retires-the-check-of-another
title: A check of one source retires the check of another
type: backlog_item
effort: M
kind: bug
priority: high
rank: 1
status: accepted
touches:
  - fes2-engine
  - fes2-index
tags:
  - meta
---

# A check of one source retires the check of another

## Problem

An entry has two sources with different URLs. Append a verification of each through MCP `kb_meta_append`, with `target: "field:sources"`, `verdict: "verified"`, the URL as `source_ref`, and `data: {"source_key": "sources", "item_id": "<url>", "verified": true}`:

1. The second record is written with `supersedes` naming the first, although it is about another source.
2. `fes meta list` shows the first as superseded, and `meta_fields` and `kb_meta` give `verified` only for the second source.
3. Edit the first source. The entry still says `verified` with no stale anchor.

Reproduced on de246bd. The first check stays in the ledger file, but no reader shows its value. Checks of two claims have the same target, so they should behave the same; that was not tried.

## Cause

`find_superseded_verification_id` (`crates/fes2-engine/src/meta/mod.rs`) and `verification_anchor_key` (`crates/fes2-index/src/epistemic/mod.rs`) compare the target and the quote. Every item of a list has the same target, `field:sources`.

## Proposal

For a record about one list item, make the item part of what is compared: its key and, because two items may share a key, its `value_hash` or the item that `find_record_item` (`fes2-model`) finds. A new check of the same item after an edit must still supersede the old one.

## Acceptance Criteria

- [ ] After a check of each of two sources, both are fresh and `meta_fields` gives both values.
- [ ] An edit of one source makes the entry stale.
- [ ] A second check of the same source supersedes the first, before and after an edit of that source.
