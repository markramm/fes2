---
id: verify-supersedes-an-already-retired-check
title: "`fes meta verify` can supersede a check that is already retired"
type: backlog_item
kind: bug
priority: low
rank: 19
status: accepted
---

# `fes meta verify` can supersede a check that is already retired

## Problem

`find_superseded_verification_id` (`crates/fes2-engine/src/meta/mod.rs`) takes the newest earlier check of the same anchor. It skips one that an `inlined` marker names, but not one that an explicit `supersedes` retired.

`r-0`, `r-1` and `r-2` all verify `field:prov`. `r-2` has `supersedes: r-1`, and a later marker names `r-2`. Then the value changes, and every reader reports `r-0` as stale. `fes meta verify` on the same field writes a record with `supersedes: r-1`, not `r-0`:

- `fes meta list`, the epistemic state and `fes lint` call the entry verified.
- `kb_meta` still gives `stale: [r-0]`, and `fes query --where verification.state=stale` still finds the entry.

Found in the cold review of [[marked-check-hides-an-older-one-still-in-force]] and reproduced. It needs a ledger that another tool wrote or that was merged.

## Fix

Also skip the ids that a record passing `retires_superseded_record` names, as `active_verification_indices_with_kbs` does. [[verification-state-query-ignores-replaced-checks]] asks for one place that works out which checks are replaced; this lookup could use it too.

## Acceptance Criteria

- [ ] In the case above the new record supersedes `r-0`, and every reader calls the entry verified with nothing stale.
