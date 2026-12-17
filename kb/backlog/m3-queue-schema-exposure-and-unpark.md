---
id: m3-queue-schema-exposure-and-unpark
title: "M3.x: Expose claimable protocol in schema/orient, add queue unpark, and guard claim"
type: backlog_item
effort: S
kind: feature
milestone: M3
priority: low
rank: 31
status: proposed
tags:
  - m3
  - queue
  - ux
---

# M3.x: Expose claimable protocol in schema/orient, add queue unpark, and guard claim

## Goal

Expose `protocols.claimable` configuration in `fes schema` and `fes orient`, and add a dedicated `fes queue unpark` verb (avoiding manual `fes patch --unset` across slot names). *(Note: `fes queue claim` guards against settled/excluded/non-claimable entries shipped in Wave 2B.)*

## Acceptance Criteria

- `fes schema` (text & JSON) surfaces `protocols.claimable` slots (`review_state`, `approved_state`, `dispatchable_states`, `ask`, `parked_awaiting`, `retest_after`).
- `fes queue unpark <id>` clears `parked_awaiting` / `retest_after` cleanly.
- `fes queue claim` rejects settled or non-claimable entries with a structured error.
