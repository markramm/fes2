---
id: start-only-dates-hint-at-point
title: "Point users to `point:` when a dated type binds only `start:`"
type: backlog_item
effort: S
kind: docs
milestone: M4
priority: medium
rank: 0
status: proposed
summary: "Binding only start: makes an entry open-ended, so a snapshot dated 2026 matches temporal.overlaps=2051. Users expect a single date."
touches:
  - fes2-surfaces
tags:
  - hallway-friction
  - temporal
  - query
---

# Point users to `point:` when a dated type binds only `start:`

## Problem

With `protocols: { temporal: { start: start_date } }`, an entry dated `2026-01-01` matches `temporal.overlaps=2051`. That is documented: `start:` without an end is open-ended, and `point:` is for single dates. In a multi-KB test, a user modelled snapshots with `start:` and read the matches as a bug.

## Decision needed

- **Recommended:** keep the behaviour, and explain `point:` in `fes guide schema`.
- **Alternative:** treat a type that never binds `end:` as a point. This changes results for KBs that rely on open-ended ranges.

## Acceptance Criteria

- `fes guide schema` says when to use `point:` and when to use `start:`.
- Whichever behaviour is chosen has a test for a type with no `end:` binding.
