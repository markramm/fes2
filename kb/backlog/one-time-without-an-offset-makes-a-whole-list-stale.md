---
id: one-time-without-an-offset-makes-a-whole-list-stale
title: One time without an offset makes moved values in the whole list stale
type: backlog_item
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
tags:
  - meta
touches:
  - fes2-engine
---

# One time without an offset makes moved values in the whole list stale

## Problem

Declare `claims[].outcome`. Claim `c1` holds `at: 2026-01-01T10:00:00+02:00`, and `fes migrate` moves its `outcome` out. Then add `at: 2026-01-01T10:00:00`, without an offset, to claim `c2`. Canonical JSON refuses such a time, so `resolve_strict_jcs_field_value` gives nothing for the list, and only the times as written are hashed. The record of `c1` holds the hash of the time in UTC, so it reads as stale though nobody changed `c1`.

If `fes meta inline` then writes a value back into another claim of that list, it also puts the time of `c1` in quotes. The record of `c1` stays stale until the quotes and the time without an offset are both gone. The value is still in the ledger.

`set_fields_keeping_times` and `FileFields` are in `crates/fes2-engine/src/meta/file_fields.rs`. Found in the review of [[moved-values-beside-a-timestamp-cannot-be-restored]]. Inline did the same before that change.

## Proposal

Take the hashed form of each item on its own, so a value that cannot be hashed affects only the item that holds it.

## Acceptance Criteria

- [ ] In the case above, `fes meta inline` restores the `outcome` of `c1`.
- [ ] `fes meta inline` leaves the time of `c1` plain.
