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

Skipping them is not enough. An older record that no marker names can still be stale, and its outcome then wins over the one in the file: the review of [[moved-values-beside-a-timestamp-cannot-be-restored]] found this, and that change left `fes claims` as it was. So also let the file's own `outcome` win over a stale record. The test `claims_gives_the_newest_outcome_after_an_inline` holds the case. `claims_still_shows_a_check_whose_outcome_inline_wrote_back` holds what the view shows today about the check itself.

A record that is not stale wins over the file too. After an inline of `outcome: verified`, change the outcome in the file to `disputed`, `null` or `''`: `fes claims` still gives `verified`, `stale: false`, with or without a timestamp in the claim (second review of the same change). The claim's hash leaves out `outcome`, so the record stays fresh. Skipping the marked records should cover this when the marker names the record. Test it, and decide what a `null` or empty outcome in the file should show.

## Acceptance Criteria

- [ ] The case above gives `outcome: verified` and `stale: false`.
- [ ] A record written after the marker is still joined to its claim.
- [ ] An outcome changed by hand to another value after an inline is the one `fes claims` gives.
