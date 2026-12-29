---
id: freshness-readers-honour-inlined-markers
title: Lint, meta list and the epistemic state must honour inlined markers
type: backlog_item
kind: bug
priority: medium
rank: 6
status: accepted
---

# Lint, meta list and the epistemic state must honour inlined markers

## Problem

A record named by a `work_log` / `verdict: "inlined"` marker is history and never stale (`docs/meta-format.md` §5.1). `kb_meta` and `--with-meta-fields` follow that rule. `fes meta list`, the entry's epistemic state and `fes lint` do not: they handle `supersedes` but not markers.

Reproduced in the cold review of PR #61. The file has `provenance: {model: m1, agent_confidence: 0.5}`, `r-1` is a verification of `field:provenance` recorded over `{model: m1}`, and `r-2` is a marker with `data.inlined: ["r-1"]`. `kb_meta` gives `history: [r-1, r-2]`, but `fes meta list` counts one stale anchor, the state is `stale`, and `fes lint` warns `stale_verification`.

`fes` does not write markers yet, so this shows only on ledgers that Pyrite wrote. It will show on `fes` ledgers too once [[inline-marks-the-records-it-writes-back]] is done.

## Fix

Skip marked records in `active_verification_indices_with_kbs` (`crates/fes2-index/src/epistemic/mod.rs`) and in the record status that `crates/fes2-engine/src/read/meta.rs` builds, using the same function as `kb_meta`.

## Acceptance Criteria

- [ ] The case above gives no stale anchor in `fes meta list`, the epistemic state and `fes lint`.
- [ ] A record written after the marker is still checked.
