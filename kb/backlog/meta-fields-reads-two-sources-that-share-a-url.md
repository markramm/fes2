---
id: meta-fields-reads-two-sources-that-share-a-url
title: "`get --with-meta-fields` loses `verified` when two sources share a URL"
type: backlog_item
summary: "Two `sources[]` items with the same `url` but different content are told apart by `value_hash` in `kb_meta`, but `meta_fields` drops both values and the entry reads as stale."
effort: S
kind: bug
priority: medium
rank: 7
status: accepted
touches:
  - fes2-model
  - fes2-patch
  - fes2-engine
tags:
  - meta
  - interop
milestone: M5
---

# `get --with-meta-fields` loses `verified` when two sources share a URL

## Problem

One page cited twice, with a different title or date each time, is ordinary. The format handles it: items with equal keys are matched by `value_hash`, and only items equal in both are duplicates.

Reproduced on 30aca87. An entry has sources titled A and B, both with `url: https://example.org/a` and `verified: true`, moved with `pyrite kb meta move`:

| Read | Result |
|---|---|
| `kb_meta.fields` | `verified: true` on both (correct, same as Pyrite) |
| `meta_fields` | both sources, `verified` missing from each |
| epistemic state | `stale`, `stale_anchors: 1` |

No value is lost on disk. A reader using `meta_fields` sees neither value, though nothing in the file changed.

## Cause

`get` rebuilds twice. `rebuild_kb_meta` follows the shared rule. `rebuild_list_split_field` (`crates/fes2-model/src/meta/rebuild.rs`) gives up when a key has more than one position ("ambiguous duplicate key"), without comparing hashes. The item lookup behind `evaluate_verification` (`crates/fes2-patch/src/anchor/verify.rs`) appears to match by key alone, which would explain the stale result; confirm this.

The shared suite has a case for this (`one-url-cited-twice`), but it grades `kb_meta`, so it passes.

## Scope

1. Match an item by key and then by `value_hash` in all three places, preferably through one function.
2. Better still, derive `meta_fields` from the `kb_meta` rebuild so the two cannot disagree.
3. `docs/meta-format.md` tells authors to add `id:` when two sources share a URL. Say that it is needed only when the two items are otherwise equal.

## Acceptance Criteria

- For the entry above, `meta_fields` and `kb_meta` both give `verified: true` for each source, and neither anchor is stale.
- Editing one of the two sources makes only that source's record stale.
- Two sources equal in key and content are still reported as duplicates, and neither gets a value.
- A test compares `meta_fields` with `kb_meta` on every shared rebuild vector with a list field.
