---
id: marked-check-hides-an-older-one-still-in-force
title: A check still in force goes stale with no warning when a marker names the one that replaced it
type: backlog_item
kind: bug
priority: low
rank: 0
status: accepted
---

# A check still in force goes stale with no warning when a marker names the one that replaced it

## Problem

`r-1` and `r-2` both verify `field:prov` over the same value, with no `supersedes`. A later `inlined` marker names only `r-2`. Then the value changes.

- `kb_meta` gives `stale: [r-1]`, and `fes query --where verification.state=stale` finds the entry.
- `fes meta list` shows `r-1` as superseded by `r-2`, the epistemic state has no stale anchor, and `fes lint` gives no `stale_verification`.

`r-2` first replaces `r-1` as the newer check of the same anchor, and the marker then retires `r-2`, so no check of the anchor is left. Before [[freshness-readers-honour-inlined-markers]] `r-2` still counted, and the entry was reported stale. Found in the maintainer's review of that change (PR #87) and reproduced.

`fes meta verify` writes `supersedes`, so this needs a ledger that another tool wrote or that was merged.

## Options

1. **Keep it.** A replaced check stays replaced. `kb_meta` and `verification.state` would then have to follow, see [[verification-state-query-ignores-replaced-checks]].
2. **Retire marked records first, then let the newest remaining check count.** `r-1` is in force again and goes stale with a warning, as in `kb_meta`. An `r-1` that was already out of date would then come back as stale, and the test `a_check_that_a_marked_one_replaced_stays_replaced` pins the opposite.

Decide this together with [[should-a-marked-check-still-count-while-fresh]].

## Decision

Option 2, by the maintainer on 2026-12-29: retire marked records first, then let the newest remaining check count. In the case above `r-1` is in force again and goes stale with a warning. The test `a_check_that_a_marked_one_replaced_stays_replaced` pins the opposite and changes with it.

## Acceptance Criteria

- [ ] The maintainer has chosen, and `docs/meta-format.md` §5.1 states the rule.
- [ ] A test pins the case above, and `kb_meta`, `fes meta list`, the epistemic state, `fes lint` and `verification.state` agree on it.
