---
id: should-a-marked-check-still-count-while-fresh
title: Decide whether a check that an inlined marker names still counts while it is fresh
type: backlog_item
kind: bug
priority: medium
status: done
---

# Decide whether a check that an inlined marker names still counts while it is fresh

## Problem

One record can be both a person's check and the holder of a declared value: a verification by `ana` with a `source_ref` and `data: {source_key: claims, item_id: k1, outcome: verified}`. `fes meta inline` writes `outcome` back to the file and names the record in its marker.

[[freshness-readers-honour-inlined-markers]] skips every marked record, because `docs/meta-format.md` §5.1 calls them history. So `fes meta inline` turns this entry from `verified` to `unverified`, though nothing it checked has changed. Before that ticket the entry stayed `verified`. Reproduced in the cold review of that change.

A record that only moved values is not affected: it never counted as a check.

What is lost is the stale warning. If the checked value changes after `inline`, the entry stays `unverified` and `fes lint` says nothing, where it used to report a stale check. `fes claims` still shows `outcome: verified`, with `stale: true`. No case gave a false `verified` (maintainer's review of PR #87).

Decide [[marked-check-hides-an-older-one-still-in-force]] together with this.

## Options

1. **Keep it.** History counts for nothing, as with `supersedes`. Whoever runs `inline` verifies again.
2. **Count a marked check while it is fresh, and never as stale.** `inline` keeps the state, but a later edit drops the entry to `unverified` with no stale warning.
3. **Have `inline` restate the check** in a new record without the value, with `supersedes`. The check stays in force and can still go stale. Pyrite would need the same rule.

Option 3 looks best: it keeps the check and its warning, and readers need no special case.
## Decision

Option 1, by the maintainer on 2026-12-29: a check that an inlined marker names is history and no longer counts. Whoever runs `fes meta inline` verifies again. PR #87 does this, states it in `docs/meta-format.md` §5.1 and pins it with a test.

## Acceptance Criteria

- [ ] The maintainer has chosen, and `docs/meta-format.md` §5.1 states the rule.
- [ ] A test runs `fes meta inline` on the entry above and pins the state.
