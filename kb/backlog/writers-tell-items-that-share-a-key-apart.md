---
id: writers-tell-items-that-share-a-key-apart
title: Writers still refuse or mix up two items that share a key
type: backlog_item
effort: M
kind: bug
priority: medium
rank: 0
status: accepted
touches:
  - fes2-engine
  - fes2-patch
tags:
  - meta
---

# Writers still refuse or mix up two items that share a key

## Problem

Readers tell two sources with one `url` apart by `value_hash` since `meta-fields-reads-two-sources-that-share-a-url`. These still go by key alone:

- `fes migrate` skips an entry whose sources share a URL and asks for an `id:`. `pyrite kb meta move` moves the same entry.
- `fes patch --set sources=...` refuses with `META_ITEM_UNMATCHED` when such sources have meta values, even if the payload leaves them unchanged.
- MCP `kb_meta_append` with `data.item_id` set to the shared URL records the hash of the first source, also when `data.source_index` is 1. A check of the second source is so recorded as a check of the first. Reproduced through MCP.
- `fes claims` does not show ledger values for two claims with one `id`, though `kb_meta` does. Read from `crates/fes2-engine/src/claims.rs`, not tried.

- `fes patch --set sources=...` does not see that a source with an `id:` has meta values when their record names it only by `source_ref`, as Pyrite writes. So it does not refuse a payload that leaves that source out. Read from `item_has_meta` in `crates/fes2-engine/src/write/meta.rs`, not tried.

The first two lose nothing. The third records a check of the wrong source.

## Proposal

Use `find_record_item` (`crates/fes2-model/src/meta/items.rs`) or its rule in each. `kb_meta_append` should refuse a key that several items share unless something else in the request picks one. Whether `fes migrate` should accept what Pyrite accepts is a decision: a test (`adr0055_interop_fixes.rs`) and a protected conformance vector pin the refusals today.
## Decision

By the maintainer on 2026-12-29: `fes migrate` accepts an entry whose sources share a URL and differ in content, as `pyrite kb meta move` does. The test in `adr0055_interop_fixes.rs` and the protected conformance vector that pin the refusal have to change with it. Items that are equal in both key and content are still refused.

## Acceptance Criteria

- [ ] `kb_meta_append` never records the hash of another item than the caller meant; when it cannot tell, it refuses and says how to choose.
- [ ] `fes migrate` and `fes patch` either accept items that differ in content, or the refusal is confirmed and `docs/meta-format.md` gives the reason.
