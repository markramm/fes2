---
id: shared-vectors-follow-pyrite-dev
title: "Bring the mirrored Pyrite vectors up to date and drop the last listed exception"
type: backlog_item
summary: "Pyrite changed `rebuild/superseded-is-history` to match FeS2's rule on lists without a split list (pyrite #3022). Re-sync the mirror after PR #61 and remove the exception it carries."
effort: S
kind: chore
priority: high
rank: 8
status: accepted
touches:
  - fes2-model
tags:
  - conformance
  - meta
  - interop
milestone: M5
---

# Bring the mirrored Pyrite vectors up to date and drop the last listed exception

**Start after PR #61 merges.** #61 fixes the `rebuild` behaviour these vectors check and adds the exception this ticket removes.

## Problem

`tests/conformance/pyrite/` on `main` is pinned at pyrite `18b9918` and holds 24 `rebuild` vectors; Pyrite `dev` at `06f7beff` holds 32. #61 moves the pin to `d33280e7`, one step short.

Running Pyrite's own runner at `06f7beff` against `fes2` 1d163e3 gives 222 passes and 7 failures at L0, all in `rebuild/`: six about which records count as history, and `whole-field-item-after-value`. #61 is meant to fix them; that was not run against its branch.

#61 also lists `superseded-is-history` in `KNOWN_REFUSED_REBUILD_VECTORS`, because the vector declared `steps[].done`, which FeS2 refuses. Pyrite #3022 (merged 2026-12-29) made Pyrite refuse it too and changed the shared vectors, so the exception should no longer be needed.

## Scope

1. Run `scripts/sync-pyrite-conformance.py --sync` from a Pyrite checkout at `06f7beff` or later on `dev`. Never edit a mirrored file by hand.
2. Remove `superseded-is-history` from `KNOWN_REFUSED_REBUILD_VECTORS`, and the list itself if it is then empty.
3. If a vector still fails, fix FeS2 or say on the PR why Pyrite is wrong. Do not add an exception without the maintainer's decision.

`meta/convert` and `meta/inline` are not mirrored yet; see [[mirror-the-convert-and-inline-vectors]].

## Acceptance Criteria

- `SOURCE.json` names a Pyrite `dev` commit at or after `06f7beff`, and `--check --pyrite-dir` passes against it.
- Every mirrored `hash`, `filename`, `parse` and `rebuild` vector passes with no listed exception.
- Pyrite's runner at that commit reports no `rebuild/` failure at L0 through `scripts/conformance-adapter.py`.
