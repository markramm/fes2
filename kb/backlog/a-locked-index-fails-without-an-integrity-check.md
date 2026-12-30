---
id: a-locked-index-fails-without-an-integrity-check
title: "A locked index fails as fast as it did, with no integrity check"
type: backlog_item
summary: "Any index error starts the check: 14.7 s instead of 10.5 s on a 431 MB index."
effort: S
kind: bug
priority: low
rank: 0
status: proposed
---

# A locked index fails as fast as it did, with no integrity check

## Problem

Found in review of [[cache-recovers-from-a-damaged-index]] (PR #92). The integrity check runs after any index error, also when SQLite said the database is busy. With the write lock held and a 431 MB index, the error came after 14.7 s, against 10.5 s before. With a small index in exclusive locking mode it was 26 s against 10.4 s.

## Wanted

An error that SQLite gives for a lock does not start the check. That needs the SQLite code to reach `set_aside_or`, which now sees only `INDEX_ERROR` and a message.

## Acceptance Criteria

- Test: with the index locked, a command fails without running the integrity check.
- The tests for damaged indexes still pass.
