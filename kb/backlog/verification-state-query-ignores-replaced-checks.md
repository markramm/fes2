---
id: verification-state-query-ignores-replaced-checks
title: "`verification.state=stale` finds entries whose stale check was replaced"
type: backlog_item
kind: bug
priority: low
status: accepted
rank: 20
---

# `verification.state=stale` finds entries whose stale check was replaced

## Problem

A newer check of the same anchor replaces an older one, even without `supersedes`. `fes meta list` shows the older one as superseded and the epistemic state ignores it. The index rows behind `verification.state` do not: `project_verifications` (`crates/fes2-protocols/src/project/mod.rs`) retires a record only when `supersedes` or an `inlined` marker names it.

Reproduced while fixing [[freshness-readers-honour-inlined-markers]]. `r-0` and `r-1` both verify `field:provenance` with no `supersedes`; `r-0` was recorded over an older value and `r-1` over the current one. The entry is `verified`, but `fes query --where verification.state=stale` returns it.

`fes meta verify` writes `supersedes`, so this shows on ledgers that another tool wrote or that were merged.

## Fix

Work out which checks are replaced in one place, and use it for the index rows, `fes meta list` and the anchor counts.

## Acceptance Criteria

- [ ] The entry above is not returned for `verification.state=stale` and is returned for `verification.state=superseded`.
