---
id: moved-values-beside-a-timestamp-cannot-be-restored
title: Values moved out from beside a timestamp with an offset cannot be restored
type: backlog_item
effort: M
kind: bug
priority: high
rank: 4
status: accepted
touches:
  - fes2-model
  - fes2-engine
tags:
  - meta
---

# Values moved out from beside a timestamp with an offset cannot be restored

## Problem

With `claims[].outcome` declared, take a claim with `at: 2026-01-01T10:00:00+02:00` and `outcome: verified`. `fes migrate` removes `outcome` from the file and writes a record whose hash has the time in UTC. `fes meta inline` then calls the record stale and does not write the value back, and `meta_fields` in `--with-meta-fields` does not show it. The value is left only in the ledger file. Pyrite's records over such a list item or mapping fail the same way.

`rebuild_meta_fields` (`crates/fes2-model/src/meta/rebuild.rs`) hashes the parsed frontmatter, where the time is still as written. So does `claims.rs` in `fes2-engine`.

`kb_meta` had the same fault and shows these values since `kb-meta-hashes-fields-as-meta-verify-does`, so it and `meta_fields` now disagree about them.

## Proposal

Give `rebuild_meta_fields` the file's text as `rebuild_kb_meta_with_text` takes it, and accept either hash. Inline works on frontmatter it has changed in memory, so it needs the text of each step. Check the hashes that inline writes when it restates a record.

## Acceptance Criteria

- [ ] `fes migrate` followed by `fes meta inline` restores a sub-key of a list item that holds a plain timestamp with an offset.
- [ ] `meta_fields`, `kb_meta` and the claims view agree on such a record, and all call it stale once the time changes.
