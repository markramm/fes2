---
id: damaged-lease-database-error-says-what-to-do
title: A damaged lease database gives an error that names the file and what to do
type: backlog_item
summary: Junk in leases.db fails every claim command with INDEX_ERROR and no hint.
effort: S
kind: bug
priority: medium
rank: 0
status: proposed
---

# A damaged lease database gives an error that names the file and what to do

## Problem

Found while doing [[cache-recovers-from-a-damaged-index]]. With junk in `<cache_dir>/leases.db`, every command that uses claims fails with `INDEX_ERROR` (exit 3), no suggestion, and no mention of `leases.db`. The automatic rebuild leaves this file alone on purpose: it holds live claims that no file can restore, and moving it would let two workers hold one item.

## Wanted

The error names `leases.db` and says what to do. Whether FeS2 may move it aside by itself is the maintainer's call.

## Acceptance Criteria

- Test: junk in `leases.db`, then `fes queue claim` fails with an error that names the file and a recovery that works.
