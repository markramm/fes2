---
id: verification-state-fresh-matches-records-that-verified-nothing
title: "`verification.state=fresh` matches records that verified nothing"
type: backlog_item
summary: "The query reads only whether a record hash matches, so moved values and `unconfirmed` records match `fresh` although the entry is `unverified`."
effort: S
kind: bug
milestone: M5
priority: low
rank: 0
status: proposed
touches:
  - fes2-protocols
  - fes2-index
tags:
  - meta
  - epistemic
---
# `verification.state=fresh` matches records that verified nothing

## Problem

`fes query --where 'verification.state=fresh'` and `graph.via.verifiable.state=fresh` read `idx_verification.state`, which says only whether a record's hash still matches. The verdict does not count, so a record that is not a passed check matches too:

- a value moved out of the file by `fes migrate` or `pyrite kb meta move`;
- a verification with verdict `unconfirmed`, or with `data.verified: false`.

Seen while fixing [[moved-source-checks-must-not-count-as-new-verifications]]. Five entries moved with `pyrite kb meta move` all have epistemic state `unverified`, and all five match `verification.state=fresh`. `fes meta list` shows the same records as `[FRESH]`.

`stale` has the same gap. Edit a source after its `verified` was moved: `fes meta stale-diff` gives `stale_count: 1`, while the entry is `unverified` with `stale_anchors: 0`. The count is right that the moved value no longer applies, but nothing says it is not a stale check.

A reader who uses this query to find checked entries gets unchecked ones. `--epistemic verified` gives the right answer.

## Options

1. Keep `fresh` as "the hash matches" and say so in the query help, pointing to `--epistemic verified`.
2. Give moved records no row in `idx_verification`, so that a move changes no query result.

## Acceptance Criteria

- The query help says what `fresh` means.
- `fes meta list` and `fes meta stale-diff` show which records are moved values, not checks.
- If option 2 is chosen, `verification.state` queries give the same result before and after a move.
