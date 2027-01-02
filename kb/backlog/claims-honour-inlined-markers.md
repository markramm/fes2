---
id: claims-honour-inlined-markers
title: "`fes claims` calls a record that an inlined marker names stale"
type: backlog_item
kind: bug
priority: medium
status: accepted
rank: 17
---

# `fes claims` calls a record that an inlined marker names stale

## Problem

A record named by a `work_log` / `verdict: "inlined"` marker is history and never stale (`docs/meta-format.md` §5.1). `fes claims` still joins it to its claim. `group_active_claim_meta_records` (`crates/fes2-engine/src/claims.rs`) skips superseded records but not marked ones.

Reproduced while fixing [[freshness-readers-honour-inlined-markers]]. Claim `k1` has `value: NEW` and `outcome: verified` in the file. `r-1` is a verification of `k1` recorded over `value: OLD`, and `r-2` is a marker with `data.inlined: ["r-1"]`. `fes claims` gives `stale: true` and `record_id: r-1`, while the entry has no stale anchor.

## Fix

Skip the records that `records_retired_by_inline` (`fes2-model`) returns, or build on `live_meta_records`. Decide first what `verifier` and `verified_at` should show for a value that was written back: they come from the record today.

## Acceptance Criteria

- [ ] The case above gives `outcome: verified` and `stale: false`.
- [ ] A record written after the marker is still joined to its claim.
