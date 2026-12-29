---
id: opening-an-index-can-fail-locked-on-windows
title: "Opening an index can fail with \"database is locked\" on Windows"
type: backlog_item
summary: A change-feed test failed once on Windows CI because setting the connection pragmas met a lock; the error is also marked as not retryable.
effort: S
kind: bug
milestone: M5
priority: medium
rank: 0
status: proposed
tags:
  - index
  - windows
---

# Opening an index can fail with "database is locked" on Windows

## Problem

On 2026-12-29 the Windows job of PR #82 failed ([attempt 1](https://github.com/markramm/fes2/actions/runs/52543511102/attempts/1); attempt 2 of the same commit passed) in `change_feed::a_sync_in_another_process_does_not_claim_a_write_as_external` with:

```text
IndexError: failed to set SQLite connection pragmas: database is locked
```

PR #82 changes nothing in `fes2-engine` or `fes2-index`. The test writes entries while a second engine syncs in a loop, so many connections open and close at once. The message comes from `init_conn` in `crates/fes2-index/src/schema/sql.rs`, which sets a 10-second `busy_timeout` in the same batch as `synchronous`. So either that wait did not apply to this lock, or it ran out. The cause was not looked into further.

The error is marked `retryable: false`, so a user with two `fes` processes on one KB could see it as final.

## Scope

1. Find which statement returns the lock error, and why the wait does not cover it.
2. Make opening an index wait for a short lock, or return a retryable error.

## Acceptance Criteria

- A test opens and closes many connections to one index while another writes, and none fails.
- The test above passes repeatedly on Windows.
