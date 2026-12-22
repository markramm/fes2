---
id: pulse-lease-staleness-thresholds
title: "Flag stale and soon-expiring leases in fes pulse"
type: backlog_item
effort: S
kind: feature
milestone: M4
priority: medium
rank: 0
status: accepted
tags:
  - pulse
  - leases
---

# Flag stale and soon-expiring leases in `fes pulse`

## Problem

`fes pulse` lists `active_leases` as Tier-2 without telling a silent or stuck worker from a healthy one, or a lease about to expire from one with time left. `PulseArgs` (`crates/fes2-surfaces/src/cli_pulse.rs`) has no option for either.

## Proposal

- Add `--stale-mins <N>`: a lease whose holder has written nothing (no entry edit and no `.kb/meta/` record on the leased item) for N minutes moves to Tier 1. A heartbeat does not count as activity: a worker that only heartbeats is the stuck case this flag exists to catch.
- Add `--expiring-mins <N>`: a lease whose TTL ends within N minutes moves to Tier 1.
- Both are off by default, so `fes pulse` output is unchanged without them.

## Acceptance Criteria

- `fes pulse --stale-mins 15 --expiring-mins 5` lists stale and expiring leases under Tier 1, with the reason, in `text`, `agent`, `oneline` and `json` formats.
- Without the flags, output matches today's (existing snapshot tests pass).
